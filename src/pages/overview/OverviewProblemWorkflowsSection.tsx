import { cleanup, computed, reduceMotion, signal, Text, View, type ViewRef } from "nsh";
import { ExternalActorBadge, WorkspaceBadge } from "../../components/SqlExecutionCard";
import { L } from "../../lib/i18n";
import {
  cleanSingleLinePreview,
  formatCompactTokens,
  isExternalActor,
  resolveWorkspaceName,
} from "../../lib/statusFormat";
import { since } from "../../lib/time";
import {
  getActiveWorkspaceId,
  getStatsScope,
  getWorkspaces,
  openEvolveDialog,
  openRevisionsDialog,
  openRunDetail,
  openWorkflowEditor,
  openWorkflowRunHistory,
  resumeWorkflowAutorun,
  selectSection,
  selectWorkspace,
  setSettingsTab,
  startWorkflowRun,
} from "../../store/appStore";
import type { ProblemWorkflowItem } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  Collapsible,
  colors,
  DropdownMenu,
  duration,
  IconButton,
  Indicator,
  MenuRow,
  MenuSep,
  pushToast,
  SettingsGroup,
  SettingsItem,
  spring,
} from "../../ui";

function problemKey(item: ProblemWorkflowItem): string {
  return `${item.workspace_id}:${item.workflow_name}`;
}

function problemStatePhrase(item: ProblemWorkflowItem): string {
  switch (item.kind) {
    case "autorun_suspended":
      return L(
        `Auto-run suspended · ${item.consecutive_failures} consecutive failures`,
        `已挂起自动运行 · 连续失败 ${item.consecutive_failures} 次`,
      );
    case "failing_streak":
      return item.consecutive_failures === 1
        ? L("Latest auto-run failed · 1 failure", "最近一次自动运行失败 · 失败 1 次")
        : L(
            `Latest auto-run failed · ${item.consecutive_failures} consecutive failures`,
            `最近一次自动运行失败 · 连续失败 ${item.consecutive_failures} 次`,
          );
    case "token_budget_exceeded": {
      const b = item.token_budget_status;
      if (b?.max_tokens) {
        return L(
          `Token budget reached · ${formatCompactTokens(b.used_tokens)} / ${formatCompactTokens(b.max_tokens)}`,
          `Token 预算已达上限 · ${formatCompactTokens(b.used_tokens)} / ${formatCompactTokens(b.max_tokens)}`,
        );
      }
      return L("Token budget reached", "Token 预算已达上限");
    }
    case "unconfigured_network": {
      const names = (item.unconfigured_networks ?? []).join(", ");
      return names
        ? L(`Unconfigured network: ${names}`, `未配置网络：${names}`)
        : L("Unconfigured network", "未配置网络");
    }
  }
}

function primaryActionLabel(item: ProblemWorkflowItem): string {
  switch (item.kind) {
    case "autorun_suspended":
      return L("Resume auto-run", "恢复自动运行");
    case "failing_streak":
      return L("View latest run", "查看最近一次运行");
    case "token_budget_exceeded":
      return L("View budget", "查看预算");
    case "unconfigured_network":
      return L("Configure network…", "配置网络…");
  }
}

/**
 * State-derived Problem workflows section (1 row per affected Workflow, auto-removed when state clears, no dismiss).
 */
export function OverviewProblemWorkflowsSection(props: {
  problems: ProblemWorkflowItem[];
  sectionRef?: (ref: ViewRef) => void;
}) {
  const busyKey = signal<string | null>(null);
  const exitRevision = signal(0);
  const activeExits = new Map<
    string,
    { item: ProblemWorkflowItem; orderIndex: number; timer: ReturnType<typeof setTimeout> }
  >();
  let prevLiveByKey = new Map<string, { item: ProblemWorkflowItem; orderIndex: number }>();
  const scopeKey = () => `${getActiveWorkspaceId()}:${getStatsScope()}`;
  let lastScopeKey = scopeKey();

  const clearExitTimers = () => {
    for (const active of activeExits.values()) clearTimeout(active.timer);
    activeExits.clear();
  };

  cleanup(clearExitTimers);

  const renderedRows = computed<Array<{ item: ProblemWorkflowItem; exiting: boolean }>>(() => {
    void exitRevision();
    const currentScopeKey = scopeKey();
    const live = props.problems;
    const liveKeys = new Set(live.map(problemKey));

    if (currentScopeKey !== lastScopeKey) {
      lastScopeKey = currentScopeKey;
      clearExitTimers();
      prevLiveByKey = new Map(
        live.map((item, idx) => [problemKey(item), { item, orderIndex: idx }]),
      );
      return live.map((item) => ({ item, exiting: false }));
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
        item: prevEntry.item,
        orderIndex: prevEntry.orderIndex,
        timer,
      });
    }

    const rows: Array<{ item: ProblemWorkflowItem; exiting: boolean }> = live.map((item) => ({
      item,
      exiting: false,
    }));
    const pendingExits = Array.from(activeExits.entries())
      .filter(([key]) => !liveKeys.has(key))
      .map(([, active]) => active)
      .sort((a, b) => a.orderIndex - b.orderIndex);
    for (const ex of pendingExits) {
      const insertAt = Math.min(Math.max(0, ex.orderIndex), rows.length);
      rows.splice(insertAt, 0, { item: ex.item, exiting: true });
    }

    const nextLiveMap = new Map<string, { item: ProblemWorkflowItem; orderIndex: number }>();
    rows.forEach((r, idx) => {
      if (!r.exiting) {
        nextLiveMap.set(problemKey(r.item), { item: r.item, orderIndex: idx });
      }
    });
    prevLiveByKey = nextLiveMap;

    return rows;
  });

  const ensureWorkspace = async (workspaceId: string) => {
    if (workspaceId && workspaceId !== getActiveWorkspaceId()) {
      await selectWorkspace(workspaceId);
    }
  };

  const handlePrimaryAction = async (item: ProblemWorkflowItem) => {
    const key = problemKey(item);
    if (busyKey() === key) return;
    switch (item.kind) {
      case "autorun_suspended": {
        busyKey.set(key);
        try {
          // Resuming clears state silently (no toast per DESIGN.md §8.7).
          await resumeWorkflowAutorun(item.workflow_name, item.workspace_id);
        } catch (err) {
          pushToast({
            title: L("Failed to resume auto-run", "恢复自动运行失败"),
            description: err instanceof Error ? err.message : String(err),
            tone: "danger",
          });
        } finally {
          busyKey.set(null);
        }
        return;
      }
      case "failing_streak": {
        if (item.latest_trace_id) {
          await openRunDetail(item.latest_trace_id);
        } else {
          await ensureWorkspace(item.workspace_id);
          await openWorkflowRunHistory(item.workflow_name);
        }
        return;
      }
      case "token_budget_exceeded": {
        await ensureWorkspace(item.workspace_id);
        await openWorkflowEditor(item.workflow_name);
        return;
      }
      case "unconfigured_network": {
        setSettingsTab("networks");
        selectSection("settings");
        return;
      }
    }
  };

  const handleOpenEditor = async (item: ProblemWorkflowItem) => {
    await ensureWorkspace(item.workspace_id);
    await openWorkflowEditor(item.workflow_name);
  };

  const handleRerunSameInput = async (item: ProblemWorkflowItem) => {
    const inputObj =
      item.latest_run_input &&
      typeof item.latest_run_input === "object" &&
      !Array.isArray(item.latest_run_input)
        ? (item.latest_run_input as Record<string, unknown>)
        : {};
    try {
      await startWorkflowRun({
        workspaceId: item.workspace_id,
        workflowName: item.workflow_name,
        input: inputObj,
        source: "studio",
        origin: { kind: "manual" },
        switchToSessions: true,
      });
    } catch (err) {
      pushToast({
        title: L("Failed to re-run workflow", "重新运行工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleViewAllRuns = async (item: ProblemWorkflowItem) => {
    await ensureWorkspace(item.workspace_id);
    await openWorkflowRunHistory(item.workflow_name);
  };

  return (
    <View
      ref={props.sectionRef}
      testID="overview-problem-workflows-section"
      style={{ gap: 8 }}
    >
      <SettingsGroup
        compactTitle
        title={L("Problem workflows", "异常工作流")}
        right={
          <If
            when={props.problems.length > 0}
            else={<Badge size="sm" variant="neutral" label={L("All clear", "一切正常")} />}
          >
            <Badge
              size="sm"
              variant="danger"
              label={L(`${props.problems.length} need action`, `${props.problems.length} 项异常`)}
            />
          </If>
        }
        cardStyle={{ backgroundColor: alpha(colors.text, 0.02) }}
      >
        <If
          when={renderedRows().length > 0}
          else={
            <SettingsItem
              compact
              first
              style={{ paddingVertical: 14, flexDirection: "row", alignItems: "center" }}
            >
              <>
                <Indicator status="done" />
                <Text style={{ fontSize: 13.5, color: colors.muted }}>
                  {L(
                    "All automated workflows are healthy.",
                    "所有自动运行工作流当前均处于正常状态。",
                  )}
                </Text>
              </>
            </SettingsItem>
          }
        >
          <View>
            <Each of={renderedRows()} key={(r) => problemKey(r.item)}>
              {(row, idx) => {
                const item = () => row().item;
                const exiting = () => row().exiting;
                const title = () => item().workflow_title?.trim() || item().workflow_name;
                const wsName = () =>
                  resolveWorkspaceName(
                    item().workspace_id,
                    item().workspace_name,
                    getWorkspaces(),
                  );
                const showWsBadge = () =>
                  (getStatsScope() === "all" || getWorkspaces().length > 1) &&
                  Boolean(wsName());
                const showActorBadge = () =>
                  isExternalActor(item().latest_actor, item().latest_origin_kind);
                const errorPreview = () => cleanSingleLinePreview(item().latest_error);
                const timestamp = () => item().suspended_at || item().latest_run_at;
                const isDanger = () =>
                  item().kind === "autorun_suspended" || item().kind === "failing_streak";

                return (
                  <Collapsible
                    open={reduceMotion() ? true : !exiting()}
                    reveal={!reduceMotion()}
                    revealSpring={spring.surface}
                    content={
                      <View
                        style={{
                          pointerEvents: exiting() ? "none" : "auto",
                          opacity: exiting() ? 0 : 1,
                          transitionProperty: "opacity",
                          transitionDuration: reduceMotion() ? duration.fade : duration.settle,
                          transitionTimingFunction: "ease-out",
                        }}
                      >
                        <SettingsItem
                          compact
                          first={idx() === 0}
                          testID={
                            exiting() ? undefined : `overview-problem-row-${item().workflow_name}`
                          }
                          style={{ flexDirection: "row", alignItems: "center" }}
                        >
                          <>
                            <Indicator status={isDanger() ? "error" : "waiting"} />
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  flexWrap: "wrap",
                                  gap: 6,
                                }}
                              >
                                <Text
                                  style={{
                                    fontSize: 13.5,
                                    fontWeight: "600",
                                    color: colors.text,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {title()}
                                </Text>
                                <If when={showWsBadge()}>
                                  <WorkspaceBadge
                                    name={wsName()}
                                    testID={
                                      exiting()
                                        ? undefined
                                        : `overview-problem-ws-${item().workflow_name}`
                                    }
                                  />
                                </If>
                                <If when={showActorBadge()}>
                                  <ExternalActorBadge
                                    actor={item().latest_actor}
                                    originKind={item().latest_origin_kind}
                                    testID={
                                      exiting()
                                        ? undefined
                                        : `overview-problem-actor-${item().workflow_name}`
                                    }
                                  />
                                </If>
                                <Text
                                  style={{
                                    fontSize: 12.5,
                                    color: isDanger() ? colors.danger : colors.warn,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {problemStatePhrase(item())}
                                </Text>
                              </View>
                              <If when={Boolean(errorPreview())}>
                                <Text
                                  style={{
                                    fontSize: 12,
                                    color: colors.muted,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {errorPreview()}
                                </Text>
                              </If>
                            </View>
                            <If when={Boolean(timestamp())}>
                              <Text
                                style={{
                                  fontSize: 12,
                                  color: colors.faint,
                                  fontVariant: ["tabular-nums"],
                                }}
                              >
                                {since(timestamp())}
                              </Text>
                            </If>
                            <Button
                              size="sm"
                              variant="secondary"
                              label={primaryActionLabel(item())}
                              loading={busyKey() === problemKey(item())}
                              testID={
                                exiting()
                                  ? undefined
                                  : `overview-problem-action-${item().workflow_name}`
                              }
                              onPress={() => void handlePrimaryAction(item())}
                            />
                            <DropdownMenu
                              placement="bottom"
                              align="end"
                              trigger={
                                <IconButton
                                  icon="more"
                                  size="sm"
                                  hasPopup
                                  label={L("More actions", "更多操作")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-problem-menu-${item().workflow_name}`
                                  }
                                />
                              }
                            >
                              <>
                                <MenuRow
                                  icon="sparkles"
                                  label={L("Evolve Fix", "生成修复候选")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-problem-menu-evolve-${item().workflow_name}`
                                  }
                                  onSelect={() => {
                                    const target = item();
                                    const sampleObj =
                                      target.latest_run_input &&
                                      typeof target.latest_run_input === "object" &&
                                      !Array.isArray(target.latest_run_input)
                                        ? (target.latest_run_input as Record<string, unknown>)
                                        : undefined;
                                    openEvolveDialog({
                                      workspaceId: target.workspace_id,
                                      workflowName: target.workflow_name,
                                      seedRunId: target.latest_trace_id ?? undefined,
                                      sampleInput: sampleObj,
                                      requirement: target.latest_error
                                        ? L(
                                            `Fix recurring workflow problem: ${target.latest_error}`,
                                            `修复工作流异常问题：${target.latest_error}`,
                                          )
                                        : "",
                                    });
                                  }}
                                />
                                <MenuRow
                                  icon="history"
                                  label={L("Revisions", "修订历史")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-problem-menu-revisions-${item().workflow_name}`
                                  }
                                  onSelect={() =>
                                    openRevisionsDialog({
                                      workspaceId: item().workspace_id,
                                      workflowName: item().workflow_name,
                                    })
                                  }
                                />
                                <MenuSep />
                                <MenuRow
                                  icon="edit"
                                  label={L("Open editor", "在编辑器中打开")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-problem-menu-editor-${item().workflow_name}`
                                  }
                                  onSelect={() => void handleOpenEditor(item())}
                                />
                                <MenuRow
                                  icon="refresh"
                                  label={L("Re-run with same input", "用相同输入重新运行")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-problem-menu-rerun-${item().workflow_name}`
                                  }
                                  onSelect={() => void handleRerunSameInput(item())}
                                />
                                <MenuSep />
                                <MenuRow
                                  icon="activity"
                                  label={L("View all runs", "查看全部运行")}
                                  testID={
                                    exiting()
                                      ? undefined
                                      : `overview-problem-menu-runs-${item().workflow_name}`
                                  }
                                  onSelect={() => void handleViewAllRuns(item())}
                                />
                              </>
                            </DropdownMenu>
                          </>
                        </SettingsItem>
                      </View>
                    }
                  />
                );
              }}
            </Each>
          </View>
        </If>
      </SettingsGroup>
    </View>
  );
}
