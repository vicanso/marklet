import { Scroll, signal, Text, View } from "nsh";
import { L } from "../../../lib/i18n";
import { stepTypeLabel } from "../../../lib/workflowI18n";
import { useWorkbenchStore } from "../../../store/workbenchStore";
import type {
  RunDetail,
  RunRecord,
  RunStatus,
  StepDefinition,
  StepExecutionRecord,
  ToolCallTrace,
} from "../../../store/types";
import {
  alpha,
  Badge,
  Button,
  Card,
  CodeBlock,
  colors,
  corner,
  Empty,
  Indicator,
  type IndicatorStatus,
  mono,
  Separator,
  tints,
} from "../../../ui";
import { StepCitationChips } from "../../CitationChips";
import {
  isSqlToolTrace,
  parseSqlRejectedError,
  SqlExecutionCard,
  SqlRejectedCallout,
} from "../../SqlExecutionCard";

export interface StepDebugInspectorProps {
  step: StepDefinition;
  stepIndex: number;
  liveRunDetail: RunDetail | null;
  onBackToConfigure: () => void;
}

function mapRunStatusToIndicator(status: RunStatus): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "completed":
      return "done";
    case "waiting_approval":
    case "waiting_input":
      return "waiting";
    case "failed":
    case "rejected":
    case "cancelled":
      return "error";
    case "queued":
      return "queued";
  }
}

function formatRunStatusLabel(status: RunStatus): string {
  switch (status) {
    case "running":
      return L("Running", "运行中");
    case "completed":
      return L("Completed", "已完成");
    case "waiting_approval":
      return L("Awaiting approval", "待审批");
    case "waiting_input":
      return L("Awaiting input", "等待输入");
    case "failed":
      return L("Failed", "失败");
    case "rejected":
      return L("Rejected", "已拒绝");
    case "cancelled":
      return L("Cancelled", "已取消");
    case "queued":
      return L("Queued", "排队中");
  }
}

function formatJsonValue(val: unknown): string {
  if (val === undefined || val === null) return "";
  if (typeof val === "string") return val;
  try {
    return JSON.stringify(val, null, 2);
  } catch {
    return String(val);
  }
}

function isSameJsonPayload(rawText: string, jsonVal: unknown): boolean {
  if (jsonVal === undefined || jsonVal === null) return false;
  const trimmed = rawText.trim();
  if (!trimmed) return false;
  try {
    return JSON.stringify(JSON.parse(trimmed)) === JSON.stringify(jsonVal);
  } catch {
    return false;
  }
}

export function StepDebugInspector(props: StepDebugInspectorProps) {
  const store = useWorkbenchStore();
  const showReasoning = signal(false);

  const execRecord = (): StepExecutionRecord | null => {
    const steps = props.liveRunDetail?.steps ?? [];
    const matches = steps.filter((s) => s.step_id === props.step.id);
    return matches.length > 0 ? matches[matches.length - 1] : null;
  };

  const linkedChildRuns = (): RunRecord[] => {
    const rec = execRecord();
    const children = props.liveRunDetail?.child_runs ?? [];
    if (!rec || children.length === 0) return [];
    const childTraceIds = new Set(
      rec.tool_calls
        .map((tc) => tc.child_trace_id)
        .filter((id): id is string => Boolean(id)),
    );
    if (childTraceIds.size > 0) {
      return children.filter((r) => childTraceIds.has(r.trace_id));
    }
    if (props.step.type === "workflow") {
      return children.filter(
        (r) =>
          !props.step.workflow ||
          r.workflow_name === props.step.workflow ||
          Object.values(props.step.cases ?? {}).includes(r.workflow_name),
      );
    }
    return [];
  };

  const stepDisplayTitle = () => props.step.title?.trim() || props.step.id;

  return (
    <View testID="wf-step-debug-inspector" style={{ flex: 1 }}>
      {/* Header bar with step identity & Back to Configure */}
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          paddingHorizontal: 14,
          paddingVertical: 10,
          borderBottomWidth: 1,
          borderBottomColor: colors.line,
          backgroundColor: colors.surface,
        }}
      >
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Text style={{ fontSize: 12, fontFamily: mono, color: colors.muted }}>
              {`#${props.stepIndex + 1}`}
            </Text>
            <Text
              style={{
                fontSize: 13.5,
                fontWeight: "600",
                color: colors.text,
                flexShrink: 1,
                numberOfLines: 1,
              }}
            >
              {stepDisplayTitle()}
            </Text>
            <Badge size="sm" variant="neutral" label={stepTypeLabel(props.step.type)} />
          </View>
          <If when={Boolean(props.step.title?.trim())}>
            <Text style={{ fontSize: 11, fontFamily: mono, color: colors.muted, numberOfLines: 1 }}>
              {props.step.id}
            </Text>
          </If>
        </View>
        <Button
          size="sm"
          variant="outline"
          icon="sliders"
          label={L("Back to Configure", "返回配置")}
          testID="wf-debug-back-to-configure"
          onPress={props.onBackToConfigure}
        />
      </View>

      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: 14, gap: 12 }}>
          <If
            when={execRecord()}
            else={
              <Empty
                icon="activity"
                title={
                  props.liveRunDetail
                    ? L("Step not executed yet", "此步骤尚未执行")
                    : L("No active debug run", "暂无调试运行记录")
                }
                description={
                  props.liveRunDetail
                    ? L(
                        "This step was not reached in the current debug run (either still queued or skipped by a branch).",
                        "当前调试运行尚未执行到该步骤（可能仍在等待或已被条件分支跳过）。",
                      )
                    : L(
                        "Start a debug run to inspect this step's input, output, tool calls, and token usage.",
                        "启动一次调试运行，即可在此查看该步骤的输入、输出、工具调用和 Token 消耗。",
                      )
                }
              />
            }
          >
            {(rec) => {
              const statusVariant = () => {
                const st = rec().status;
                if (st === "completed") return "accent" as const;
                if (st === "failed" || st === "rejected" || st === "cancelled") {
                  return "danger" as const;
                }
                if (st === "waiting_approval" || st === "waiting_input") {
                  return "warn" as const;
                }
                return "info" as const;
              };

              return (
                <View style={{ gap: 12 }}>
                  {/* Execution Status & Metrics */}
                  <Card>
                    <View style={{ gap: 8 }}>
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                        }}
                      >
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                          <Indicator status={mapRunStatusToIndicator(rec().status)} />
                          <Badge
                            size="sm"
                            variant={statusVariant()}
                            label={formatRunStatusLabel(rec().status)}
                          />
                          <If when={rec().model}>
                            {(m) => (
                              <Text style={{ fontSize: 11.5, fontFamily: mono, color: colors.muted }}>
                                {m()}
                              </Text>
                            )}
                          </If>
                        </View>
                        <Text style={{ fontSize: 11.5, fontFamily: mono, color: colors.muted }}>
                          {`${rec().latency_ms}ms`}
                        </Text>
                      </View>

                      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
                        <Text style={{ fontSize: 11.5, color: colors.muted }}>
                          {`${L("Tokens", "Token")}: ${rec().token_usage.prompt_tokens} in / ${rec().token_usage.completion_tokens} out`}
                        </Text>
                        <If when={(rec().token_usage.cached_prompt_tokens ?? 0) > 0}>
                          <Text style={{ fontSize: 11.5, color: colors.muted }}>
                            {`${L("Cached", "缓存")}: ${rec().token_usage.cached_prompt_tokens}`}
                          </Text>
                        </If>
                        <If when={(rec().attempts ?? 1) > 1}>
                          <Text style={{ fontSize: 11.5, color: colors.warn }}>
                            {`${L("Attempts", "重试次数")}: ${rec().attempts}`}
                          </Text>
                        </If>
                      </View>
                    </View>
                  </Card>

                  {/* Error / SQL Rejected */}
                  <If when={rec().error}>
                    {(errText) => (
                      <If
                        when={parseSqlRejectedError(errText())}
                        else={
                          <View
                            style={{
                              padding: 10,
                              borderRadius: corner.field,
                              borderCurve: "continuous",
                              borderWidth: 1,
                              borderColor: alpha(colors.danger, 0.25),
                              backgroundColor: alpha(colors.danger, 0.07),
                              gap: 4,
                            }}
                          >
                            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.danger }}>
                              {L("Step error", "步骤错误")}
                            </Text>
                            <Text style={{ fontSize: 12, fontFamily: mono, color: colors.danger }}>
                              {errText()}
                            </Text>
                          </View>
                        }
                      >
                        {(rejected) => <SqlRejectedCallout rejected={rejected()} />}
                      </If>
                    )}
                  </If>

                  {/* Branch Decision */}
                  <If when={rec().branch_decision}>
                    {(bd) => (
                      <View
                        style={{
                          padding: 10,
                          borderRadius: corner.field,
                          borderCurve: "continuous",
                          borderWidth: 1,
                          borderColor: alpha(colors.info, 0.3),
                          backgroundColor: tints.info,
                          gap: 4,
                        }}
                      >
                        <Text style={{ fontSize: 12, fontWeight: "600", color: colors.info }}>
                          {L("Branch decision", "分支路由结果")}
                        </Text>
                        <Text style={{ fontSize: 12, fontFamily: mono, color: colors.text }}>
                          {`${bd().on_value} (${bd().matched_case}) -> ${bd().target_step_id}`}
                        </Text>
                      </View>
                    )}
                  </If>

                  {/* Step Input */}
                  <If when={Boolean(rec().input_summary.trim())}>
                    <View style={{ gap: 6 }}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                        {L("Input", "输入")}
                      </Text>
                      <CodeBlock text={rec().input_summary} />
                    </View>
                  </If>

                  {/* Thinking / Reasoning trace */}
                  <If when={rec().reasoning_text?.trim() ? rec().reasoning_text! : null}>
                    {(reasoning) => (
                      <View style={{ gap: 6 }}>
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            justifyContent: "space-between",
                          }}
                        >
                          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                            {L("Reasoning", "推理过程")}
                          </Text>
                          <Button
                            size="sm"
                            variant="ghost"
                            label={showReasoning() ? L("Hide", "收起") : L("Show", "展开")}
                            onPress={() => showReasoning.set(!showReasoning())}
                          />
                        </View>
                        <If when={showReasoning()}>
                          <CodeBlock text={reasoning()} />
                        </If>
                      </View>
                    )}
                  </If>

                  {/* Tool Calls (including SQL cards) */}
                  <If when={rec().tool_calls.length > 0}>
                    <View style={{ gap: 8 }}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                        {`${L("Tool calls", "工具调用")} (${rec().tool_calls.length})`}
                      </Text>
                      <Each of={rec().tool_calls} key={(tc) => tc.call_id}>
                        {(tc) => (
                          <If
                            when={isSqlToolTrace(tc())}
                            else={<DebugToolCallCard call={tc()} />}
                          >
                            <SqlExecutionCard call={tc()} />
                          </If>
                        )}
                      </Each>
                    </View>
                  </If>

                  {/* Step Output */}
                  <If
                    when={
                      Boolean(rec().output_text.trim()) ||
                      (rec().output_json !== undefined && rec().output_json !== null)
                    }
                  >
                    <View style={{ gap: 6 }}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                        {L("Output", "输出")}
                      </Text>
                      <If
                        when={
                          Boolean(rec().output_text.trim()) &&
                          !isSameJsonPayload(rec().output_text, rec().output_json)
                        }
                      >
                        <CodeBlock text={rec().output_text} />
                      </If>
                      <If when={rec().output_json !== undefined && rec().output_json !== null}>
                        <CodeBlock text={formatJsonValue(rec().output_json)} />
                      </If>
                    </View>
                  </If>

                  {/* Step Citations */}
                  <If when={props.liveRunDetail}>
                    {(detail) => (
                      <StepCitationChips
                        step={rec()}
                        allSteps={detail().steps}
                        testIdPrefix={`wf-step-debug-cite-${props.step.id}`}
                      />
                    )}
                  </If>

                  {/* Child Subworkflow Runs */}
                  <If when={linkedChildRuns().length > 0}>
                    <Separator />
                    <View style={{ gap: 6 }}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                        {`${L("Child workflow runs", "子工作流运行")} (${linkedChildRuns().length})`}
                      </Text>
                      <Each of={linkedChildRuns()} key={(r) => r.trace_id}>
                        {(child) => (
                          <Card>
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 8,
                              }}
                            >
                              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                                  {child().workflow_name}
                                </Text>
                                <Text style={{ fontSize: 11, fontFamily: mono, color: colors.muted }}>
                                  {`${formatRunStatusLabel(child().status)} · ${child().trace_id.slice(0, 8)}`}
                                </Text>
                              </View>
                              <Button
                                size="sm"
                                variant="outline"
                                label={L("Inspect run", "查看运行")}
                                onPress={() => void store.shell.openRunDetail(child().trace_id)}
                              />
                            </View>
                          </Card>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              );
            }}
          </If>
        </View>
      </Scroll>
    </View>
  );
}

function DebugToolCallCard(props: { call: ToolCallTrace }) {
  const expanded = signal(false);
  const argsText = () => formatJsonValue(props.call.arguments);

  return (
    <Card>
      <View style={{ gap: 6 }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flex: 1, minWidth: 0 }}>
            <Text
              style={{
                fontSize: 12,
                fontWeight: "600",
                fontFamily: mono,
                color: colors.text,
                flexShrink: 1,
                numberOfLines: 1,
              }}
            >
              {props.call.tool_name}
            </Text>
            <Badge
              size="sm"
              variant={props.call.status === "ok" ? "accent" : "danger"}
              label={props.call.status}
            />
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Text style={{ fontSize: 11, fontFamily: mono, color: colors.muted }}>
              {`${props.call.latency_ms}ms`}
            </Text>
            <Button
              size="sm"
              variant="ghost"
              label={expanded() ? L("Less", "收起") : L("Details", "详情")}
              onPress={() => expanded.set(!expanded())}
            />
          </View>
        </View>

        <If when={Boolean(props.call.output_summary.trim())}>
          <Text
            style={{
              fontSize: 12,
              color: colors.muted,
              ...(expanded() ? null : { numberOfLines: 3 }),
            }}
          >
            {props.call.output_summary}
          </Text>
        </If>

        <If when={expanded() && Boolean(argsText())}>
          <CodeBlock text={argsText()} />
        </If>
      </View>
    </Card>
  );
}
