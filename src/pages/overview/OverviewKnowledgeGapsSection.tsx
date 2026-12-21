import { cleanup, computed, reduceMotion, signal, Text, View } from "nsh";
import { L, localizeActor } from "../../lib/i18n";
import { since } from "../../lib/time";
import {
  dismissKnowledgeGap,
  getActiveWorkspaceId,
  getKnowledgeGaps,
  isKnowledgeGapsLoading,
  openEvolveDialog,
  openRunDetail,
  refreshKnowledgeGaps,
  saveRunAsEvalCase,
} from "../../store/appStore";
import type { KnowledgeGapGroup, KnowledgeGapsResponse } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  duration,
  Empty,
  Icon,
  IconButton,
  pushToast,
  spring,
  tints,
} from "../../ui";
import { OverviewKnowledgeGapWriteModal } from "./OverviewKnowledgeGapWriteModal";

export interface OverviewKnowledgeGapsSectionProps {
  gapsOverride?: KnowledgeGapsResponse | null;
  onEvolveGap?: (gap: KnowledgeGapGroup) => void;
}

/** 30-day Knowledge Gaps aggregation panel with Add-to-Eval, Write-to-KB approval modal, and Dismiss actions. */
export function OverviewKnowledgeGapsSection(props: OverviewKnowledgeGapsSectionProps) {
  const modalGap = signal<KnowledgeGapGroup | null>(null);
  const addingEvalKey = signal<string | null>(null);
  const addedEvalKeys = signal<Record<string, boolean>>({});
  const dismissingKey = signal<string | null>(null);

  const gapsData = (): KnowledgeGapsResponse | null =>
    props.gapsOverride !== undefined ? props.gapsOverride : getKnowledgeGaps();

  const gaps = () => gapsData()?.gaps ?? [];
  const unresolvedDown = () => gapsData()?.total_unresolved_down ?? 0;

  const exitRevision = signal(0);
  const activeExits = new Map<
    string,
    { gap: KnowledgeGapGroup; orderIndex: number; timer: ReturnType<typeof setTimeout> }
  >();
  let prevLiveByKey = new Map<string, { gap: KnowledgeGapGroup; orderIndex: number }>();
  let lastWorkspaceId = props.gapsOverride !== undefined ? "__override__" : getActiveWorkspaceId();

  const clearExitTimers = () => {
    for (const active of activeExits.values()) clearTimeout(active.timer);
    activeExits.clear();
  };

  cleanup(clearExitTimers);

  const renderedGaps = computed<
    Array<{ gap: KnowledgeGapGroup; exiting: boolean; liveIndex: number }>
  >(() => {
    void exitRevision();
    const wsKey = props.gapsOverride !== undefined ? "__override__" : getActiveWorkspaceId();
    const live = gaps();
    const liveKeys = new Set(live.map((g) => g.group_key));

    if (wsKey !== lastWorkspaceId) {
      lastWorkspaceId = wsKey;
      clearExitTimers();
      prevLiveByKey = new Map(
        live.map((gap, idx) => [gap.group_key, { gap, orderIndex: idx }]),
      );
      return live.map((gap, liveIndex) => ({ gap, exiting: false, liveIndex }));
    }

    for (const key of liveKeys) {
      const reviving = activeExits.get(key);
      if (reviving) {
        clearTimeout(reviving.timer);
        activeExits.delete(key);
      }
    }

    const exitDurationMs = reduceMotion() ? duration.fade : 360;
    for (const [prevKey, prevEntry] of prevLiveByKey.entries()) {
      if (liveKeys.has(prevKey) || activeExits.has(prevKey)) continue;
      const timer = setTimeout(() => {
        if (activeExits.delete(prevKey)) {
          exitRevision.update((n) => n + 1);
        }
      }, exitDurationMs);
      activeExits.set(prevKey, {
        gap: prevEntry.gap,
        orderIndex: prevEntry.orderIndex,
        timer,
      });
    }

    const rows: Array<{ gap: KnowledgeGapGroup; exiting: boolean; liveIndex: number }> = live.map(
      (gap, liveIndex) => ({ gap, exiting: false, liveIndex }),
    );
    const pendingExits = Array.from(activeExits.entries())
      .filter(([key]) => !liveKeys.has(key))
      .map(([, active]) => active)
      .sort((a, b) => a.orderIndex - b.orderIndex);
    for (const ex of pendingExits) {
      const insertAt = Math.min(Math.max(0, ex.orderIndex), rows.length);
      rows.splice(insertAt, 0, { gap: ex.gap, exiting: true, liveIndex: -1 });
    }

    const nextLiveMap = new Map<string, { gap: KnowledgeGapGroup; orderIndex: number }>();
    rows.forEach((r, idx) => {
      if (!r.exiting) {
        nextLiveMap.set(r.gap.group_key, { gap: r.gap, orderIndex: idx });
      }
    });
    prevLiveByKey = nextLiveMap;

    return rows;
  });

  const handleAddToEval = async (gap: KnowledgeGapGroup) => {
    const latestRun = gap.latest_runs[0];
    if (!latestRun || addingEvalKey() === gap.group_key) return;
    addingEvalKey.set(gap.group_key);
    try {
      await saveRunAsEvalCase(
        latestRun.workflow_name,
        latestRun.trace_id,
        undefined,
        getActiveWorkspaceId(),
      );
      addedEvalKeys.update((prev) => ({ ...prev, [gap.group_key]: true }));
    } finally {
      addingEvalKey.set(null);
    }
  };

  const handleDismiss = async (gap: KnowledgeGapGroup) => {
    if (dismissingKey() === gap.group_key) return;
    dismissingKey.set(gap.group_key);
    try {
      await dismissKnowledgeGap(gap.group_key, getActiveWorkspaceId());
      pushToast({
        title: L("Dismissed knowledge gap", "已忽略该知识缺口"),
        tone: "info",
        timeoutMs: 2500,
      });
    } finally {
      dismissingKey.set(null);
    }
  };

  return (
    <View testID="overview-knowledge-gaps-section" style={{ gap: 10 }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <Text style={{ fontSize: 13, fontWeight: "600", color: colors.muted }}>
            {L("Quality", "质量")}
          </Text>
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {L("Feedback & knowledge gaps", "反馈与知识缺口")}
          </Text>
          <Badge
            size="sm"
            variant="neutral"
            label={L(`Last ${gapsData()?.days ?? 30}d`, `近 ${gapsData()?.days ?? 30} 天`)}
          />
          <If when={unresolvedDown() > 0}>
            <Badge
              testID="overview-quality-unresolved-badge"
              size="sm"
              variant="danger"
              label={L(`${unresolvedDown()} unresolved`, `${unresolvedDown()} 条待处理`)}
            />
          </If>
        </View>
        <IconButton
          icon="refresh"
          size="sm"
          label={L("Refresh knowledge gaps", "刷新知识缺口")}
          testID="overview-gaps-refresh-btn"
          disabled={isKnowledgeGapsLoading()}
          onPress={() => void refreshKnowledgeGaps(getActiveWorkspaceId())}
        />
      </View>

      <If when={renderedGaps().length === 0}>
        <View
          testID="overview-knowledge-gaps-empty"
          style={{
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: colors.surface,
            padding: 18,
          }}
        >
          <Empty
            icon="book-check"
            title={L("No open knowledge gaps", "暂无未解决的知识缺口")}
            description={L(
              "Empty knowledge searches, citation failures, and negative feedback from Studio or API runs are grouped here.",
              "空知识检索、引用验证失败及负向反馈会自动汇总至此，支持一键加入评测或写入知识库。",
            )}
          />
        </View>
      </If>

      <If when={renderedGaps().length > 0}>
        <View>
          <Each of={renderedGaps()} key={(entry) => entry.gap.group_key}>
            {(entry, idx) => {
              const gap = () => entry().gap;
              const exiting = () => entry().exiting;
              const liveIdx = () => entry().liveIndex;
              const latestRun = () => gap().latest_runs[0];
              return (
                <Collapsible
                  open={reduceMotion() ? true : !exiting()}
                  reveal={!reduceMotion()}
                  revealSpring={spring.surface}
                  content={
                    <View
                      style={{
                        paddingBottom: idx() < renderedGaps().length - 1 ? 10 : 0,
                        pointerEvents: exiting() ? "none" : "auto",
                        opacity: exiting() ? 0 : 1,
                        transitionProperty: "opacity",
                        transitionDuration: reduceMotion() ? duration.fade : duration.settle,
                        transitionTimingFunction: "ease-out",
                      }}
                    >
                      <View
                        testID={exiting() ? undefined : `overview-gap-card-${liveIdx()}`}
                        style={{
                          borderRadius: corner.field,
                          borderCurve: "continuous",
                          borderWidth: 1,
                          borderColor: cardEdge(),
                          backgroundColor: colors.surface,
                          padding: 14,
                          gap: 10,
                        }}
                      >
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "flex-start",
                      justifyContent: "space-between",
                      gap: 10,
                      flexWrap: "wrap",
                    }}
                  >
                    <View style={{ flex: 1, minWidth: 200, gap: 4 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Icon name="feedback-gap" size={14} tint={colors.warn} />
                        <Text
                          style={{
                            fontSize: 13.5,
                            fontWeight: "600",
                            color: colors.text,
                            flex: 1,
                          }}
                        >
                          {gap().sample_question}
                        </Text>
                      </View>
                      <If when={Boolean(latestRun())}>
                        <Text style={{ fontSize: 12, color: colors.faint }}>
                          {L(
                            `${latestRun()!.workflow_name} · ${latestRun()!.actor.display_name || localizeActor(latestRun()!.actor.id)} · ${since(latestRun()!.started_at)}`,
                            `${latestRun()!.workflow_name} · ${latestRun()!.actor.display_name || localizeActor(latestRun()!.actor.id)} · ${since(latestRun()!.started_at)}`,
                          )}
                        </Text>
                      </If>
                    </View>

                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                      <Badge
                        size="sm"
                        variant="accent"
                        label={L(`${gap().count}×`, `${gap().count} 次`)}
                      />
                      <If when={gap().signals.empty > 0}>
                        <Badge
                          size="sm"
                          variant="neutral"
                          label={L(`Empty ×${gap().signals.empty}`, `空检索 ×${gap().signals.empty}`)}
                        />
                      </If>
                      <If when={gap().signals.citation > 0}>
                        <Badge
                          size="sm"
                          variant="warn"
                          label={L(`Citation ×${gap().signals.citation}`, `引用缺失 ×${gap().signals.citation}`)}
                        />
                      </If>
                      <If when={gap().signals.down > 0}>
                        <Badge
                          size="sm"
                          variant="danger"
                          label={L(`Down ×${gap().signals.down}`, `负向 ×${gap().signals.down}`)}
                        />
                      </If>
                    </View>
                  </View>

                  <If when={Boolean(gap().latest_correction)}>
                    <View
                      style={{
                        padding: 10,
                        borderRadius: corner.item,
                        borderWidth: 1,
                        borderColor: alpha(colors.info, 0.25),
                        backgroundColor: tints.info,
                        gap: 2,
                      }}
                    >
                      <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.info }}>
                        {L("Latest correction", "最新纠正建议")}
                      </Text>
                      <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.text }}>
                        {gap().latest_correction!}
                      </Text>
                    </View>
                  </If>

                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      flexWrap: "wrap",
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                      <Button
                        size="sm"
                        variant="outline"
                        icon={addedEvalKeys()[gap().group_key] ? "check" : "layers"}
                        checked={Boolean(addedEvalKeys()[gap().group_key])}
                        loading={addingEvalKey() === gap().group_key}
                        disabled={!latestRun() || addingEvalKey() === gap().group_key}
                        label={L("Add to Eval Suite", "加入评测集")}
                        testID={exiting() ? undefined : `overview-gap-add-eval-${liveIdx()}`}
                        onPress={() => void handleAddToEval(gap())}
                      />
                      <Button
                        size="sm"
                        variant="outline"
                        icon="sparkles"
                        label={L("Evolve", "优化修复")}
                        testID={exiting() ? undefined : `overview-gap-evolve-${liveIdx()}`}
                        onPress={() => {
                          const currentGap = gap();
                          if (props.onEvolveGap) {
                            props.onEvolveGap(currentGap);
                            return;
                          }
                          const runRef = currentGap.latest_runs[0];
                          const correction = currentGap.latest_correction?.trim();
                          openEvolveDialog({
                            workspaceId: getActiveWorkspaceId(),
                            workflowName: runRef?.workflow_name,
                            feedbackId: currentGap.feedback_ids[0],
                            gapQuery: currentGap.sample_question,
                            seedRunId: runRef?.trace_id,
                            requirement: correction
                              ? L(
                                  `Fix knowledge gap for "${currentGap.sample_question}": ${correction}`,
                                  `修复「${currentGap.sample_question}」相关问题：${correction}`,
                                )
                              : L(
                                  `Improve workflow handling for unresolved query: ${currentGap.sample_question}`,
                                  `改进工作流对未解决问题的处理：${currentGap.sample_question}`,
                                ),
                          });
                        }}
                      />
                      <Button
                        size="sm"
                        variant="primary"
                        icon="book-check"
                        label={L("Write correction to knowledge base", "写入纠正说明到知识库")}
                        testID={exiting() ? undefined : `overview-gap-write-kb-${liveIdx()}`}
                        onPress={() => modalGap.set(gap())}
                      />
                      <If when={Boolean(latestRun())}>
                        <Button
                          size="sm"
                          variant="ghost"
                          icon="activity"
                          label={L("Trace", "查看详情")}
                          testID={exiting() ? undefined : `overview-gap-trace-${liveIdx()}`}
                          onPress={() => void openRunDetail(latestRun()!.trace_id)}
                        />
                      </If>
                    </View>

                    <Button
                      size="sm"
                      variant="ghost"
                      icon="close"
                      loading={dismissingKey() === gap().group_key}
                      disabled={dismissingKey() === gap().group_key}
                      label={L("Dismiss", "忽略")}
                      testID={exiting() ? undefined : `overview-gap-dismiss-${liveIdx()}`}
                      onPress={() => void handleDismiss(gap())}
                    />
                  </View>
                      </View>
                    </View>
                  }
                />
              );
            }}
          </Each>
        </View>
      </If>

      <OverviewKnowledgeGapWriteModal gap={modalGap()} onClose={() => modalGap.set(null)} />
    </View>
  );
}
