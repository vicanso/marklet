import { computed, effect, linkedSignal, signal, Text, View } from "nsh";
import { L, localizeActor } from "../lib/i18n";
import { formatLocalClock } from "../lib/time";
import { getFeedbackForRun, openEvolveDialog, refreshRunFeedback, submitRunFeedback } from "../store/appStore";
import type { Actor, FeedbackRating, FeedbackRecord } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  duration,
  fill,
  Icon,
  SectionLabel,
  Textarea,
  tints,
} from "../ui";

export interface RunFeedbackSectionProps {
  traceId: string;
  workspaceId: string;
  workflowName?: string;
  actor?: Actor;
  compact?: boolean;
  entries?: FeedbackRecord[];
  onSubmitFeedback?: (rating: FeedbackRating, correction?: string) => Promise<void> | void;
  onEvolveFeedback?: (entry: FeedbackRecord) => void;
}

/** Terminal-run 👍/👎 feedback controls, correction composer, and submitted feedback log. */
export function RunFeedbackSection(props: RunFeedbackSectionProps) {
  const traceKey = computed(() => props.traceId);
  const activeRating = linkedSignal<FeedbackRating | null>(() => {
    void traceKey();
    return null;
  });
  const correctionDraft = linkedSignal(() => {
    void traceKey();
    return "";
  });
  const submitting = signal(false);
  let lastFetchedTrace = "";

  effect(() => {
    const tid = props.traceId;
    if (props.entries !== undefined || !tid || !props.workspaceId || tid === lastFetchedTrace) {
      return;
    }
    lastFetchedTrace = tid;
    void refreshRunFeedback(props.workspaceId, tid);
  });

  const feedbackEntries = (): FeedbackRecord[] =>
    props.entries !== undefined ? props.entries : getFeedbackForRun(props.traceId);

  const hasUp = () =>
    activeRating() === "up" ||
    (activeRating() === null && feedbackEntries()[0]?.rating === "up");

  const hasDown = () =>
    activeRating() === "down" ||
    (activeRating() === null && feedbackEntries()[0]?.rating === "down");

  const submit = async (rating: FeedbackRating, correction?: string) => {
    if (submitting()) return;
    submitting.set(true);
    try {
      const cleaned = correction?.trim() || undefined;
      if (props.onSubmitFeedback) {
        await props.onSubmitFeedback(rating, cleaned);
      } else {
        await submitRunFeedback(props.traceId, {
          rating,
          correction: cleaned,
          actor: props.actor,
          source: "studio",
          workspaceId: props.workspaceId,
        });
      }
      correctionDraft.set("");
      activeRating.set(null);
    } finally {
      submitting.set(false);
    }
  };

  return (
    <View testID="run-feedback-section" style={{ gap: props.compact ? 8 : 10 }}>
      <If
        when={!props.compact}
        else={
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
            {L("Feedback", "运行反馈")}
          </Text>
        }
      >
        <SectionLabel title={L("Feedback", "运行反馈")} />
      </If>

      <View
        style={{
          padding: props.compact ? 10 : 14,
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: cardEdge(),
          backgroundColor: colors.surface,
          gap: 10,
        }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <Text style={{ fontSize: 12.5, color: colors.muted }}>
            {L("Was this run answer accurate and well-grounded?", "本次运行结果是否准确且依据充分？")}
          </Text>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Button
              size="sm"
              variant={hasUp() ? "secondary" : "outline"}
              icon="thumbs-up"
              checked={hasUp()}
              loading={submitting() && activeRating() === "up"}
              disabled={submitting()}
              label={L("Helpful", "有帮助")}
              testID="run-feedback-up-btn"
              accessibilityLabel={L("Mark run helpful", "标记为有帮助")}
              onPress={() => {
                activeRating.set("up");
                void submit("up", correctionDraft());
              }}
            />
            <Button
              size="sm"
              variant={hasDown() ? "danger" : "outline"}
              icon="thumbs-down"
              checked={hasDown()}
              disabled={submitting()}
              label={L("Needs fix", "需改进")}
              testID="run-feedback-down-btn"
              accessibilityLabel={L("Report issue with run", "反馈结果问题并填写纠正")}
              onPress={() => activeRating.set("down")}
            />
          </View>
        </View>

        <If when={activeRating() === "down"}>
          <View
            testID="run-feedback-correction-form"
            style={{
              paddingTop: 8,
              borderTopWidth: 1,
              borderColor: colors.border,
              gap: 8,
              transitionProperty: "background-color",
              transitionDuration: duration.quick,
            }}
          >
            <Textarea
              testID="run-feedback-correction-input"
              accessibilityLabel={L("Feedback correction text", "反馈纠正说明")}
              value={correctionDraft()}
              placeholder={L(
                "Describe the missing policy, wrong SQL filter, or expected answer…",
                "请补充缺失的知识文档、错误 SQL 条件或预期答案…",
              )}
              onChange={(val) => correctionDraft.set(val)}
            />
            <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
              <Button
                size="sm"
                variant="ghost"
                label={L("Cancel", "取消")}
                testID="run-feedback-cancel-btn"
                disabled={submitting()}
                onPress={() => {
                  activeRating.set(null);
                  correctionDraft.set("");
                }}
              />
              <Button
                size="sm"
                variant="primary"
                icon="check"
                label={L("Submit feedback", "提交反馈")}
                testID="run-feedback-submit-btn"
                loading={submitting()}
                disabled={submitting()}
                onPress={() => void submit("down", correctionDraft())}
              />
            </View>
          </View>
        </If>

        <If when={feedbackEntries().length > 0}>
          <View
            testID="run-feedback-list"
            style={{
              paddingTop: 8,
              borderTopWidth: 1,
              borderColor: colors.border,
              gap: 6,
            }}
          >
            <Each of={feedbackEntries()} key={(entry) => entry.id}>
              {(entry) => (
                <View
                  testID={`run-feedback-entry-${entry().id}`}
                  style={{
                    padding: 8,
                    borderRadius: corner.item,
                    borderWidth: 1,
                    borderColor: alpha(
                      entry().rating === "down" ? colors.danger : colors.info,
                      0.25,
                    ),
                    backgroundColor:
                      entry().rating === "down" ? tints.danger : tints.info,
                    gap: 4,
                  }}
                >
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
                      <Icon
                        name={entry().rating === "down" ? "thumbs-down" : "thumbs-up"}
                        size={12}
                        tint={entry().rating === "down" ? colors.danger : colors.info}
                      />
                      <Badge
                        size="sm"
                        variant={entry().rating === "down" ? "danger" : "info"}
                        label={
                          entry().rating === "down"
                            ? L("Needs fix", "需改进")
                            : L("Helpful", "有帮助")
                        }
                      />
                      <Badge
                        size="sm"
                        variant="neutral"
                        label={entry().actor.display_name || localizeActor(entry().actor.id)}
                      />
                      <If when={Boolean(entry().resolved_at)}>
                        <Badge size="sm" variant="info" label={L("Resolved", "已解决")} />
                      </If>
                    </View>
                    <Text style={{ fontSize: 11, color: colors.faint }}>
                      {`${entry().source} · ${formatLocalClock(entry().created_at, true)}`}
                    </Text>
                  </View>
                  <If when={Boolean(entry().correction)}>
                    <View selectable>
                      <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.text }}>
                        {entry().correction!}
                      </Text>
                    </View>
                  </If>
                  <If when={entry().rating === "down"}>
                    <View style={{ flexDirection: "row", justifyContent: "flex-end", paddingTop: 2 }}>
                      <Button
                        size="sm"
                        variant="outline"
                        icon="sparkles"
                        label={L("Evolve", "优化修复")}
                        testID={`run-feedback-evolve-${entry().id}`}
                        onPress={() => {
                          const item = entry();
                          if (props.onEvolveFeedback) {
                            props.onEvolveFeedback(item);
                            return;
                          }
                          openEvolveDialog({
                            workspaceId: props.workspaceId,
                            workflowName: props.workflowName,
                            feedbackId: item.id,
                            seedRunId: props.traceId,
                            requirement: item.correction?.trim()
                              ? L(
                                  `Address run feedback: ${item.correction.trim()}`,
                                  `根据用户反馈修复工作流：${item.correction.trim()}`,
                                )
                              : "",
                          });
                        }}
                      />
                    </View>
                  </If>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>
    </View>
  );
}
