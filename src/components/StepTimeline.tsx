import { signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { formatIntComma } from "../lib/statusFormat";
import { formatDuration } from "../lib/time";
import type { StepDefinition, StepExecutionRecord } from "../store/types";
import {
  alpha,
  Badge,
  CodeBlock,
  colors,
  duration,
  fill,
  Icon,
  Indicator,
  type IndicatorStatus,
  mono,
} from "../ui";
import { StepCitationChips } from "./CitationChips";
import {
  isSqlToolTrace,
  parseSqlRejectedError,
  SqlExecutionCard,
  SqlRejectedCallout,
} from "./SqlExecutionCard";

function stepIndicatorStatus(status: string): IndicatorStatus {
  switch (status) {
    case "running":
      return "running";
    case "queued":
      return "queued";
    case "waiting_approval":
    case "waiting_input":
      return "waiting";
    case "completed":
      return "done";
    case "failed":
    case "rejected":
      return "error";
    default:
      return "idle";
  }
}

function prettyJson(val: unknown): string {
  if (val === undefined || val === null) return "";
  if (typeof val === "string") return val;
  try {
    return JSON.stringify(val, null, 2);
  } catch {
    return String(val);
  }
}

export interface StepTimelineProps {
  steps: StepExecutionRecord[];
  compact?: boolean;
}

function stepHasSqlOrError(step: StepExecutionRecord): boolean {
  return (
    Boolean(step.error?.trim()) ||
    step.tool_calls.some(isSqlToolTrace) ||
    Boolean(step.citations?.some((c) => !c.valid))
  );
}

/** Flat collapsible execution timeline; the last step and SQL/errored steps start expanded. */
export function StepTimeline(props: StepTimelineProps) {
  const toggled = signal<Record<string, boolean>>({});
  const reasoningOpen = signal<Record<string, boolean>>({});

  const isExpanded = (step: StepExecutionRecord, index: number) => {
    const manual = toggled()[step.step_id];
    if (manual !== undefined) return manual;
    return index === props.steps.length - 1 || stepHasSqlOrError(step);
  };

  const toggle = (step: StepExecutionRecord, index: number) => {
    const next = !isExpanded(step, index);
    toggled.update((prev) => ({ ...prev, [step.step_id]: next }));
  };

  const isReasoningExpanded = (stepKey: string) => Boolean(reasoningOpen()[stepKey]);
  const toggleReasoning = (stepKey: string) => {
    reasoningOpen.update((prev) => ({ ...prev, [stepKey]: !prev[stepKey] }));
  };

  return (
    <View style={{ gap: 2 }}>
      <Each of={props.steps} key={(s) => `${s.step_index}:${s.step_id}`}>
        {(step, idx) => {
          const open = () => isExpanded(step(), idx());
          return (
            <View>
              <View
                role="button"
                testID={`step-row-${step().step_id}`}
                accessibilityLabel={L(`Step ${step().step_id}`, `步骤 ${step().step_id}`)}
                accessibilityState={{ expanded: open() }}
                onPress={() => toggle(step(), idx())}
                hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                style={{
                  minHeight: props.compact ? 32 : 36,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 8,
                  paddingVertical: 6,
                  borderRadius: 8,
                  borderCurve: "continuous",
                }}
              >
                <Indicator status={stepIndicatorStatus(step().status)} />
                <Text
                  style={{
                    fontFamily: mono,
                    fontSize: 13.5,
                    fontWeight: "500",
                    color: colors.text,
                    numberOfLines: 1,
                  }}
                >
                  {step().step_id}
                </Text>
                <Badge size="sm" label={step().step_type} variant="neutral" />
                <View style={{ flex: 1 }} />
                <Text
                  style={{
                    fontSize: 12.5,
                    color: colors.faint,
                    fontVariant: ["tabular-nums"],
                  }}
                >
                  {formatDuration(step().latency_ms)}
                </Text>
                <If when={step().token_usage.total_tokens > 0}>
                  <Text
                    style={{
                      fontSize: 12.5,
                      color: colors.faint,
                      fontVariant: ["tabular-nums"],
                    }}
                  >
                    {props.compact
                      ? `${step().token_usage.estimated ? "~" : ""}${formatIntComma(step().token_usage.total_tokens)} tok`
                      : `${step().token_usage.estimated ? "~" : ""}${formatIntComma(step().token_usage.total_tokens)} tok · ${L(
                          `in ${formatIntComma(step().token_usage.prompt_tokens)} / out ${formatIntComma(step().token_usage.completion_tokens)}`,
                          `入 ${formatIntComma(step().token_usage.prompt_tokens)} / 出 ${formatIntComma(step().token_usage.completion_tokens)}`,
                        )}`}
                  </Text>
                </If>
                <View
                  style={{
                    transform: [{ rotate: open() ? "90deg" : "0deg" }],
                    transitionProperty: "transform",
                    transitionDuration: duration.settle,
                    transitionTimingFunction: "ease-out",
                  }}
                >
                  <Icon name="chevron" size={14} tint={colors.faint} />
                </View>
              </View>

              <If when={open()}>
                <View style={{ paddingLeft: 20, paddingTop: 4, paddingBottom: 12, gap: 10 }}>
                  <If when={Boolean(step().input_summary)}>
                    <View style={{ gap: 4 }}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                        {L("Input", "输入")}
                      </Text>
                      <CodeBlock text={step().input_summary} />
                    </View>
                  </If>

                  <Each of={step().tool_calls} key={(tc) => tc.call_id}>
                    {(tc) => (
                      <If
                        when={isSqlToolTrace(tc())}
                        else={
                          <View style={{ gap: 6 }}>
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                              <Text style={{ fontFamily: mono, fontSize: 13, fontWeight: "500", color: colors.text }}>
                                {tc().tool_name}
                              </Text>
                              <If when={tc().require_approval}>
                                <Badge size="sm" variant="warn" label={L("approval", "需审批")} />
                              </If>
                              <View style={{ flex: 1 }} />
                              <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                                {formatDuration(tc().latency_ms)}
                              </Text>
                            </View>
                            <CodeBlock text={prettyJson(tc().arguments)} />
                            <If when={Boolean(tc().output_summary)}>
                              <CodeBlock text={tc().output_summary} />
                            </If>
                          </View>
                        }
                      >
                        <SqlExecutionCard call={tc()} />
                      </If>
                    )}
                  </Each>

                  <If when={Boolean(step().branch_decision)}>
                    <Text style={{ fontSize: 13, fontFamily: mono, color: colors.text }}>
                      {`${step().branch_decision!.on_value} → ${step().branch_decision!.matched_case} → ${step().branch_decision!.target_step_id}`}
                    </Text>
                  </If>

                  <If
                    when={
                      step().token_usage.total_tokens > 0 ||
                      step().token_usage.prompt_tokens > 0 ||
                      step().token_usage.completion_tokens > 0 ||
                      Boolean(step().token_usage.estimated)
                    }
                  >
                    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, alignItems: "center" }}>
                      <Text style={{ fontSize: 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                        {[
                          L(
                            `Total ${formatIntComma(step().token_usage.total_tokens)}`,
                            `总计 ${formatIntComma(step().token_usage.total_tokens)}`,
                          ),
                          L(
                            `In ${formatIntComma(step().token_usage.prompt_tokens)}`,
                            `输入 ${formatIntComma(step().token_usage.prompt_tokens)}`,
                          ),
                          L(
                            `Out ${formatIntComma(step().token_usage.completion_tokens)}`,
                            `输出 ${formatIntComma(step().token_usage.completion_tokens)}`,
                          ),
                          ...((step().token_usage.cached_prompt_tokens ?? 0) > 0
                            ? [
                                L(
                                  `Cached ${formatIntComma(step().token_usage.cached_prompt_tokens)}`,
                                  `缓存 ${formatIntComma(step().token_usage.cached_prompt_tokens)}`,
                                ),
                              ]
                            : []),
                          ...((step().token_usage.reasoning_tokens ?? 0) > 0
                            ? [
                                L(
                                  `Reasoning ${formatIntComma(step().token_usage.reasoning_tokens)}`,
                                  `推理 ${formatIntComma(step().token_usage.reasoning_tokens)}`,
                                ),
                              ]
                            : []),
                        ].join(" · ")}
                      </Text>
                      <If when={Boolean(step().token_usage.estimated)}>
                        <Badge size="sm" variant="warn" label={L("~Estimated", "~估算")} />
                      </If>
                    </View>
                  </If>

                  <If when={Boolean(step().reasoning_text)}>
                    <View style={{ gap: 4 }}>
                      <View
                        role="button"
                        testID={`step-thinking-toggle-${step().step_id}`}
                        accessibilityLabel={L("Toggle reasoning trace", "展开或收起思考过程")}
                        onPress={() => toggleReasoning(`${step().step_index}:${step().step_id}`)}
                        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                        style={{
                          minHeight: 28,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 6,
                          paddingHorizontal: 8,
                          borderRadius: 6,
                        }}
                      >
                        <Icon name="brain" size={13} tint={colors.muted} />
                        <Text style={{ fontSize: 12, fontWeight: "600", color: colors.muted }}>
                          {L("Thinking", "思考过程")}
                        </Text>
                        <Icon
                          name={isReasoningExpanded(`${step().step_index}:${step().step_id}`) ? "chevron-down" : "chevron"}
                          size={12}
                          tint={colors.faint}
                        />
                      </View>
                      <If when={isReasoningExpanded(`${step().step_index}:${step().step_id}`)}>
                        <CodeBlock text={step().reasoning_text!} />
                      </If>
                    </View>
                  </If>

                  <If when={step().output_json !== undefined && step().output_json !== null}>
                    <View style={{ gap: 4 }}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                        {L("Structured output", "结构化输出")}
                      </Text>
                      <CodeBlock text={prettyJson(step().output_json)} />
                    </View>
                  </If>

                  <StepCitationChips
                    step={step()}
                    allSteps={props.steps}
                    testIdPrefix={`step-${step().step_index}-${step().step_id}-cit`}
                  />

                  <If
                    when={
                      Boolean(step().error) &&
                      !(
                        Boolean(parseSqlRejectedError(step().error)) &&
                        step().tool_calls.some((tc) => Boolean(parseSqlRejectedError(tc.output_summary)))
                      )
                    }
                  >
                    <If
                      when={Boolean(parseSqlRejectedError(step().error))}
                      else={<Text style={{ fontSize: 13, color: colors.danger }}>{step().error!}</Text>}
                    >
                      <SqlRejectedCallout
                        rejected={parseSqlRejectedError(step().error)!}
                        testID={`step-sql-rejected-${step().step_id}`}
                      />
                    </If>
                  </If>
                </View>
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

/** Static step topology graph list for the Workflow Studio split/graph views. */
export function WorkflowGraphList(props: { steps: StepDefinition[] }) {
  return (
    <View style={{ gap: 4 }}>
      <Each of={props.steps} key={(s) => s.id}>
        {(st) => (
          <View
            style={{
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderRadius: 8,
              borderCurve: "continuous",
              backgroundColor: colors.inset,
              gap: 6,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Badge
                size="sm"
                label={st().type}
                variant={
                  st().type === "branch" ? "info" : st().type === "workflow" ? "accent" : "neutral"
                }
              />
              <If when={st().type === "end"}>
                <Badge size="sm" label="0 tok" variant="neutral" />
              </If>
              <Text style={{ fontFamily: mono, fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                {st().id}
              </Text>
              <If when={Boolean(st().tool)}>
                <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.muted }}>
                  {`→ ${st().tool}`}
                </Text>
              </If>
              <If when={st().type === "workflow" && Boolean(st().workflow)}>
                <Text style={{ fontFamily: mono, fontSize: 12.5, color: colors.muted }}>
                  {`⇒ ${st().workflow}`}
                </Text>
              </If>
              <If when={Boolean(st().foreach)}>
                <Badge size="sm" label={L("Fan-out", "批量")} variant="info" />
              </If>
              <If when={Boolean(st().checkpoint_key)}>
                <Badge size="sm" label={L("checkpoint", "防重")} variant="neutral" />
              </If>
              <If when={typeof st().max_visits === "number"}>
                <Badge size="sm" label={`≤${String(st().max_visits)}`} variant="neutral" />
              </If>
              <View style={{ flex: 1 }} />
              <If when={Boolean(st().citations)}>
                <Badge
                  size="sm"
                  label={L(`citations: ${st().citations}`, `引用: ${st().citations}`)}
                  variant={st().citations === "required" ? "info" : "neutral"}
                />
              </If>
              <If when={Boolean(st().append_context)}>
                <Badge size="sm" label={L("+context", "+上下文")} variant="neutral" />
              </If>
              <If when={Boolean(st().terminal)}>
                <Badge size="sm" label={L("terminal", "终点")} variant="accent" />
              </If>
              <If when={Boolean(st().next)}>
                <Text style={{ fontFamily: mono, fontSize: 12, color: colors.faint }}>
                  {L(`next: ${st().next}`, `下一步: ${st().next}`)}
                </Text>
              </If>
            </View>

            <If when={Boolean(st().tools && st().tools!.length > 0)}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, paddingLeft: 4 }}>
                <Each of={st().tools ?? []} key={(t) => t}>
                  {(t) => <Badge size="sm" label={t()} variant="neutral" />}
                </Each>
              </View>
            </If>

            <If when={Boolean(st().cases && Object.keys(st().cases!).length > 0)}>
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6, paddingLeft: 4 }}>
                <Each of={Object.entries(st().cases ?? {})} key={([k]) => k}>
                  {(entry) => (
                    <Badge size="sm" variant="info" label={`${entry()[0]} → ${entry()[1]}`} />
                  )}
                </Each>
              </View>
            </If>
          </View>
        )}
      </Each>
    </View>
  );
}
