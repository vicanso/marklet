import { computed, effect, reduceMotion, Scroll, signal, Text, View } from "nsh";
import {
  buildPayloadFromSchemaValues,
  initSchemaFormValues,
} from "../../components/SchemaInputForm";
import { TokenBudgetBadge } from "../../components/TokenBudgetView";
import { L } from "../../lib/i18n";
import { getUiDensity } from "../../lib/preferences";
import { formatScheduleExpression } from "../../lib/workflowI18n";
import { applyTemplateIdentity } from "../../lib/workflowTemplates";
import {
  closeWorkflowEditor,
  createWorkflow,
  deleteWorkflow,
  getActiveWorkspaceId,
  getSelectedWorkflowName,
  getWorkflowDetail,
  getWorkflowDirectoryFilter,
  getWorkflows,
  isSidebarOpen,
  isWorkflowEditorOpen,
  openEvolveDialog,
  openRevisionsDialog,
  openWorkflow,
  openWorkflowEditor,
  openWorkflowRunHistory,
  resumeWorkflowAutorun,
  setSidebarOpen,
  setWorkflowDirectoryFilter,
  startWorkflowRun,
  toggleWorkflowSchedule,
  type WorkflowDirectoryFilter,
} from "../../store/appStore";
import { apiJson } from "../../store/state";
import type { TriggerConfig, WorkflowDetail, WorkflowSummary } from "../../store/types";
import {
  ActionSurface,
  alpha,
  Badge,
  Button,
  cardEdge,
  Column,
  colors,
  confirmDestructiveAction,
  corner,
  DropdownMenu,
  duration,
  Empty,
  fill,
  focusRing,
  Icon,
  IconButton,
  MenuRow,
  MenuSep,
  mono,
  PageBar,
  press,
  pushToast,
  SearchField,
  Segmented,
  size,
  spring,
  springTiming,
  Switch,
} from "../../ui";

const WORKFLOW_COL_MIN_W = 200;
const AUTORUN_COL_W = 248;
const STATUS_COL_W = 184;
const ACTIONS_COL_W = size.controlSm * 5 + 2 * 4;

export interface WorkflowDirectoryViewProps {
  onOpenNewWorkflow: () => void;
  onOpenSaveTemplate: (source: {
    name: string;
    description?: string | null;
    markdown?: string;
  }) => Promise<void> | void;
}

function workflowTitleOf(wf: WorkflowSummary): string {
  return ((wf as { title?: string | null }).title ?? "").trim();
}

export function WorkflowDirectoryView(props: WorkflowDirectoryViewProps) {
  const searchQuery = signal("");
  const togglingScheduleName = signal<string | null>(null);
  const resumingAutorunName = signal<string | null>(null);
  const fetchedTriggersByKey = signal<Record<string, TriggerConfig[]>>({});
  const scrollY = signal(0);
  const isScrolled = computed(() => scrollY() > 2);
  const requestedTriggerKeys = new Set<string>();

  const isCompact = () => getUiDensity() === "compact";

  // Keep trigger badges accurate when WorkflowSummary omits triggers.
  effect(() => {
    const wsId = getActiveWorkspaceId();
    for (const wf of getWorkflows()) {
      if ((wf as { triggers?: TriggerConfig[] }).triggers !== undefined) continue;
      const cacheKey = `${wsId}:${wf.name}:${wf.step_count}:${wf.error_count}`;
      if (requestedTriggerKeys.has(cacheKey)) continue;
      requestedTriggerKeys.add(cacheKey);
      void apiJson<{ workflow: WorkflowDetail }>(
        "GET",
        `/api/v1/workspaces/${encodeURIComponent(wsId)}/workflows/${encodeURIComponent(wf.name)}`,
      )
        .then((res) => {
          const triggers = res.workflow?.parsed?.triggers ?? [];
          fetchedTriggersByKey.update((prev) => ({
            ...prev,
            [`${wsId}:${wf.name}`]: triggers,
          }));
        })
        .catch(() => {});
    }
  });

  // Reflect live edits to the currently open workflow's triggers immediately.
  effect(() => {
    const det = getWorkflowDetail();
    const wsId = getActiveWorkspaceId();
    if (!det?.name || !det.parsed) return;
    const triggers = det.parsed.triggers ?? [];
    fetchedTriggersByKey.update((prev) => ({
      ...prev,
      [`${wsId}:${det.name}`]: triggers,
    }));
  });

  const triggersFor = (wf: WorkflowSummary): TriggerConfig[] => {
    const summaryTriggers = (wf as { triggers?: TriggerConfig[] }).triggers;
    if (Array.isArray(summaryTriggers)) return summaryTriggers;
    const det = getWorkflowDetail();
    if (det && det.name === wf.name && det.parsed?.triggers) {
      return det.parsed.triggers;
    }
    return fetchedTriggersByKey()[`${getActiveWorkspaceId()}:${wf.name}`] ?? [];
  };

  const hasAutorun = (wf: WorkflowSummary): boolean =>
    Boolean(wf.schedule) || triggersFor(wf).length > 0;

  const autorunCount = computed(() => getWorkflows().filter((w) => hasAutorun(w)).length);

  const filteredWorkflows = computed(() => {
    const q = searchQuery().trim().toLowerCase();
    const dirFilter = getWorkflowDirectoryFilter();
    return getWorkflows().filter((w) => {
      if (dirFilter === "autorun" && !hasAutorun(w)) return false;
      if (!q) return true;
      return (
        workflowTitleOf(w).toLowerCase().includes(q) ||
        w.name.toLowerCase().includes(q) ||
        (w.description ?? "").toLowerCase().includes(q) ||
        (w.model ?? "").toLowerCase().includes(q)
      );
    });
  });

  const handleToggleSchedule = async (wfName: string, enabled: boolean) => {
    if (togglingScheduleName()) return;
    togglingScheduleName.set(wfName);
    try {
      await toggleWorkflowSchedule(getActiveWorkspaceId(), wfName, enabled);
    } catch (err) {
      pushToast({
        title: L("Failed to toggle schedule", "切换定时触发失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      togglingScheduleName.set(null);
    }
  };

  const handleResumeAutorun = async (wfName: string) => {
    if (resumingAutorunName()) return;
    resumingAutorunName.set(wfName);
    try {
      await resumeWorkflowAutorun(wfName, getActiveWorkspaceId());
    } catch (err) {
      pushToast({
        title: L("Failed to resume auto-run", "恢复自动运行失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      resumingAutorunName.set(null);
    }
  };

  const handleQuickRunFromList = async (wf: WorkflowSummary) => {
    if (wf.error_count > 0) return;
    try {
      const defaults = initSchemaFormValues(wf.inputs);
      const payload = buildPayloadFromSchemaValues(wf.inputs, defaults);
      await startWorkflowRun({
        workspaceId: getActiveWorkspaceId(),
        workflowName: wf.name,
        input: payload,
        source: "studio",
        origin: "manual",
        switchToSessions: true,
      });
    } catch (err) {
      pushToast({
        title: L("Failed to run workflow", "启动工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleDuplicateWorkflow = async (wf: WorkflowSummary) => {
    try {
      await openWorkflow(wf.name);
      const sourceRaw = getWorkflowDetail()?.raw_markdown;
      if (!sourceRaw) return;
      const taken = new Set(getWorkflows().map((w) => w.name));
      let copyName = `${wf.name}_copy`;
      let i = 2;
      while (taken.has(copyName)) {
        copyName = `${wf.name}_copy_${i}`;
        i += 1;
      }
      const sourceTitle = workflowTitleOf(wf);
      const copyTitle = sourceTitle
        ? L(`${sourceTitle} (Copy)`, `${sourceTitle} 副本`)
        : undefined;
      const nextMd = applyTemplateIdentity(sourceRaw, copyName, copyTitle);
      await createWorkflow(copyName, nextMd);
    } catch (err) {
      pushToast({
        title: L("Failed to duplicate workflow", "复制工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleDeleteWorkflow = async (wf: WorkflowSummary) => {
    const displayLabel = workflowTitleOf(wf) || wf.name;
    const ok = await confirmDestructiveAction({
      title: L(`Delete "${displayLabel}"?`, `确认删除「${displayLabel}」？`),
      description: L(
        `This permanently removes workflows/${wf.name}.md from the workspace.`,
        `此操作将从工作区永久删除 workflows/${wf.name}.md 文件。`,
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!ok) return;
    try {
      await deleteWorkflow(wf.name);
      if (getSelectedWorkflowName() === wf.name && isWorkflowEditorOpen()) {
        closeWorkflowEditor();
      }
    } catch (err) {
      pushToast({
        title: L("Failed to delete workflow", "删除工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  return (
    <View style={{ flex: 1, position: "relative" }}>
      <Scroll
        testID="workflows-directory-scroll"
        style={{ flex: 1 }}
        contentStyle={{ paddingTop: size.bar }}
        scrollbarInset={{ top: size.bar }}
        onScroll={(e) => scrollY.set(e.offset.y)}
      >
        <Column gap={14}>
          <If when={getWorkflows().length > 0}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 10,
                flexWrap: "wrap",
              }}
            >
              <Segmented
                size="small"
                value={getWorkflowDirectoryFilter()}
                accessibilityLabel={L("Filter workflows by auto-run", "按自动运行筛选工作流")}
                options={[
                  {
                    value: "all",
                    label: L("All", "全部"),
                    count: getWorkflows().length,
                    testID: "wf-dir-filter-all",
                  },
                  {
                    value: "autorun",
                    label: L("Auto-run", "自动运行"),
                    count: autorunCount(),
                    testID: "wf-dir-filter-autorun",
                  },
                ]}
                onChange={(val) => setWorkflowDirectoryFilter(val as WorkflowDirectoryFilter)}
              />
              <SearchField
                testID="wf-search-input"
                value={searchQuery()}
                placeholder={L(
                  "Search workflows by title, name, description, or model…",
                  "按标题、名称、描述或模型筛选工作流…",
                )}
                clearLabel={L("Clear search", "清空搜索")}
                onChange={(val) => searchQuery.set(val)}
                onSubmit={() => {}}
                onClear={() => searchQuery.set("")}
                style={{ flex: 1, minWidth: 220 }}
              />
            </View>
          </If>

          <If
            when={getWorkflows().length > 0}
            else={
              <Empty
                icon="workflow"
                title={L("No workflows found", "暂无工作流")}
                description={L(
                  "Create a workflow tailored to your goal—Q&A, data lookup, automation, or a blank canvas.",
                  "按目标创建工作流——问答、查数分析、定时脚本、事件触发或空白画布。",
                )}
                action={
                  <Button
                    variant="primary"
                    icon="plus"
                    label={L("New workflow", "新建工作流")}
                    onPress={props.onOpenNewWorkflow}
                  />
                }
              />
            }
          >
            <If
              when={filteredWorkflows().length > 0}
              else={
                <Empty
                  icon={getWorkflowDirectoryFilter() === "autorun" && !searchQuery().trim() ? "calendar-clock" : "search"}
                  title={
                    getWorkflowDirectoryFilter() === "autorun" && !searchQuery().trim()
                      ? L("No auto-run workflows", "暂无自动运行工作流")
                      : L("No matching workflows", "没有匹配的工作流")
                  }
                  description={
                    getWorkflowDirectoryFilter() === "autorun" && !searchQuery().trim()
                      ? L(
                          "Enable a schedule or add a Webhook / File watch trigger in a workflow, or create one via New workflow.",
                          "可在工作流中启用定时运行、添加 Webhook / 文件监听触发器，或在「新建工作流」中选择「定时执行脚本」。",
                        )
                      : L(
                          "Try another keyword or clear the filter.",
                          "尝试更换关键词或清空搜索条件。",
                        )
                  }
                  action={
                    <Button
                      size="sm"
                      variant="outline"
                      label={
                        getWorkflowDirectoryFilter() === "autorun" && !searchQuery().trim()
                          ? L("Show all workflows", "查看全部工作流")
                          : L("Clear filter", "清空筛选")
                      }
                      onPress={() => {
                        searchQuery.set("");
                        setWorkflowDirectoryFilter("all");
                      }}
                    />
                  }
                />
              }
            >
              <View style={{ gap: isCompact() ? 1 : 2 }}>
                {/* Column header spine */}
                <View
                  testID="wf-dir-header"
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 10,
                    paddingBottom: 6,
                    borderBottomWidth: 1,
                    borderBottomColor: cardEdge(),
                  }}
                >
                  <Text
                    testID="wf-dir-col-workflow"
                    style={{
                      flex: 1,
                      minWidth: WORKFLOW_COL_MIN_W,
                      fontSize: 12,
                      fontWeight: "600",
                      color: colors.muted,
                      numberOfLines: 1,
                    }}
                  >
                    {L("Workflow", "工作流")}
                  </Text>
                  <Text
                    testID="wf-dir-col-autorun"
                    style={{
                      width: AUTORUN_COL_W,
                      flexShrink: 0,
                      fontSize: 12,
                      fontWeight: "600",
                      color: colors.muted,
                      numberOfLines: 1,
                    }}
                  >
                    {L("Auto-run", "自动运行")}
                  </Text>
                  <Text
                    testID="wf-dir-col-status"
                    style={{
                      width: STATUS_COL_W,
                      flexShrink: 0,
                      textAlign: "right",
                      fontSize: 12,
                      fontWeight: "600",
                      color: colors.muted,
                      numberOfLines: 1,
                    }}
                  >
                    {L("Status", "配置与状态")}
                  </Text>
                  <View style={{ width: ACTIONS_COL_W, flexShrink: 0 }} />
                </View>

                <Each of={filteredWorkflows()} key={(w) => w.file_name}>
                  {(wf) => {
                    const wfTitle = () => workflowTitleOf(wf());
                    const hasDistinctTitle = () => Boolean(wfTitle() && wfTitle() !== wf().name);
                    const primaryLabel = () => wfTitle() || wf().name;
                    const trigs = () => triggersFor(wf());
                    const webhookTrigs = () =>
                      trigs().filter((t) => (t.type ?? "").toLowerCase() === "webhook");
                    const fileWatchTrigs = () =>
                      trigs().filter((t) => (t.type ?? "").toLowerCase() === "file_watch");
                    const activeWebhook = () => webhookTrigs().some((t) => t.enabled !== false);
                    const activeFileWatch = () => fileWatchTrigs().some((t) => t.enabled !== false);
                    const scheduleLabel = () => {
                      const nets = (wf().schedule!.network ?? []).map((n) => n.trim()).filter(Boolean);
                      const netSuffix = nets.length > 0 ? ` · @${nets.join(",")}` : "";
                      const exprText = formatScheduleExpression(wf().schedule!.expression);
                      return wf().schedule!.enabled
                        ? `${L(`Schedule · ${exprText}`, `定时 · ${exprText}`)}${netSuffix}`
                        : `${L(`Paused · ${exprText}`, `已暂停 · ${exprText}`)}${netSuffix}`;
                    };

                    return (
                      <View
                        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                        style={{
                          minHeight: isCompact() ? 44 : 54,
                          flexDirection: "row",
                          alignItems: "center",
                          flexWrap: "wrap",
                          gap: 8,
                          paddingHorizontal: 10,
                          paddingVertical: isCompact() ? 6 : 8,
                          borderRadius: corner.item,
                          borderCurve: "continuous",
                          transitionProperty: "background-color",
                          transitionDuration: duration.quick,
                          transitionTimingFunction: "ease-out",
                        }}
                      >
                        {/* Main row pressable — sibling to Auto-run toggle and action IconButtons */}
                        <ActionSurface
                          testID={`workflow-item-${wf().name}`}
                          accessibilityLabel={primaryLabel()}
                          onPress={() => void openWorkflowEditor(wf().name)}
                          activeStyle={
                            reduceMotion()
                              ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
                              : {
                                  backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                                  transform: [{ scale: press.row }],
                                }
                          }
                          focusVisibleStyle={focusRing()}
                          style={{
                            flex: 1,
                            minWidth: WORKFLOW_COL_MIN_W,
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 12,
                            paddingVertical: 2,
                            paddingHorizontal: 2,
                            borderRadius: corner.icon,
                            borderCurve: "continuous",
                            transitionProperty: reduceMotion()
                              ? "background-color"
                              : "background-color, transform",
                            transitionDuration: duration.press,
                            transitionTimingFunction: reduceMotion()
                              ? "ease-out"
                              : springTiming(spring.press),
                          }}
                        >
                          <>
                            <Icon name="document" size={17} tint={colors.muted} />
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minWidth: 0, flexWrap: "wrap" }}>
                                <Text
                                  style={{
                                    flexShrink: 1,
                                    fontFamily: hasDistinctTitle() ? undefined : mono,
                                    fontSize: isCompact() ? 13.5 : 14.5,
                                    fontWeight: "500",
                                    color: colors.text,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {primaryLabel()}
                                </Text>
                                <If when={hasDistinctTitle()}>
                                  <Text
                                    style={{
                                      flexShrink: 1,
                                      fontFamily: mono,
                                      fontSize: 12,
                                      color: colors.faint,
                                      numberOfLines: 1,
                                    }}
                                  >
                                    {wf().name}
                                  </Text>
                                </If>
                                <If when={Boolean(wf().published)}>
                                  <Badge
                                    testID={`wf-published-badge-${wf().name}`}
                                    size="sm"
                                    variant="info"
                                    label={
                                      wf().published_mcp_eligible
                                        ? L("Published · MCP", "已发布 · MCP")
                                        : L("Published", "已发布")
                                    }
                                  />
                                </If>
                              </View>
                              <If when={Boolean(wf().description)}>
                                <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 1 }}>
                                  {wf().description!}
                                </Text>
                              </If>
                              <Text
                                style={{
                                  fontSize: 11.5,
                                  color: colors.faint,
                                  fontVariant: ["tabular-nums"],
                                  numberOfLines: 1,
                                }}
                              >
                                {L(
                                  `${wf().model || "default"} · ${wf().step_count} steps`,
                                  `${wf().model || "默认"} · ${wf().step_count} 步`,
                                )}
                              </Text>
                            </View>
                          </>
                        </ActionSurface>

                        {/* Auto-run column (Schedule + Webhook / File watch chips & quick schedule toggle) */}
                        <View
                          testID={`wf-autorun-${wf().name}`}
                          style={{
                            width: AUTORUN_COL_W,
                            minWidth: 0,
                            overflow: "hidden",
                            flexDirection: "row",
                            alignItems: "center",
                            flexWrap: "wrap",
                            gap: 6,
                            flexShrink: 0,
                          }}
                        >
                          <If when={Boolean(wf().schedule)}>
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 6,
                                maxWidth: "100%",
                                minWidth: 0,
                              }}
                            >
                              <Switch
                                testID={`wf-dir-schedule-toggle-${wf().name}`}
                                label={L(
                                  `Toggle schedule for ${primaryLabel()}`,
                                  `启停定时运行 ${primaryLabel()}`,
                                )}
                                checked={Boolean(wf().schedule!.enabled)}
                                disabled={togglingScheduleName() === wf().name}
                                onChange={(checked) => void handleToggleSchedule(wf().name, checked)}
                              />
                              <Badge
                                testID={`wf-autorun-schedule-badge-${wf().name}`}
                                size="sm"
                                variant={wf().schedule!.enabled ? "info" : "neutral"}
                                label={scheduleLabel()}
                                tooltip={scheduleLabel()}
                              />
                            </View>
                          </If>
                          <If when={webhookTrigs().length > 0}>
                            <Badge
                              size="sm"
                              variant={activeWebhook() ? "info" : "neutral"}
                              label="Webhook"
                            />
                          </If>
                          <If when={fileWatchTrigs().length > 0}>
                            <Badge
                              size="sm"
                              variant={activeFileWatch() ? "info" : "neutral"}
                              label={L("File watch", "文件监听")}
                            />
                          </If>
                          <If when={Boolean(wf().autorun_state?.suspended)}>
                            <View
                              style={{
                                flexDirection: "row",
                                alignItems: "center",
                                gap: 6,
                              }}
                            >
                              <Badge
                                testID={`wf-autorun-suspended-badge-${wf().name}`}
                                size="sm"
                                variant="danger"
                                label={L("Suspended", "已挂起")}
                              />
                              <Button
                                size="sm"
                                variant="outline"
                                label={L("Resume", "恢复")}
                                loading={resumingAutorunName() === wf().name}
                                testID={`wf-autorun-resume-${wf().name}`}
                                onPress={() => void handleResumeAutorun(wf().name)}
                              />
                            </View>
                          </If>
                          <If
                            when={
                              !wf().schedule &&
                              trigs().length === 0 &&
                              !wf().autorun_state?.suspended
                            }
                          >
                            <Text style={{ fontSize: 12, color: colors.faint }}>—</Text>
                          </If>
                        </View>

                        {/* Metadata & Validation Status */}
                        <View
                          testID={`wf-status-${wf().name}`}
                          style={{
                            width: STATUS_COL_W,
                            minWidth: 0,
                            overflow: "hidden",
                            flexDirection: "row",
                            alignItems: "center",
                            justifyContent: "flex-end",
                            gap: 6,
                            flexShrink: 0,
                          }}
                        >
                          <TokenBudgetBadge
                            status={wf().token_budget_status}
                            testID={`wf-list-budget-${wf().name}`}
                          />
                          <Badge
                            variant={wf().error_count > 0 ? "danger" : "neutral"}
                            label={
                              wf().error_count > 0
                                ? L(`${wf().error_count} errors`, `${wf().error_count} 处错误`)
                                : L("valid", "已就绪")
                            }
                          />
                        </View>

                        {/* Quick Row Actions (sibling views) */}
                        <View
                          style={{
                            width: ACTIONS_COL_W,
                            justifyContent: "flex-end",
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 2,
                            flexShrink: 0,
                          }}
                        >
                          <IconButton
                            icon="play"
                            size="sm"
                            label={L("Quick run", "快速运行")}
                            testID={`wf-quick-run-${wf().name}`}
                            disabled={wf().error_count > 0}
                            onPress={() => void handleQuickRunFromList(wf())}
                          />
                          <IconButton
                            icon="sparkles"
                            size="sm"
                            label={L("Evolve", "优化")}
                            testID={`wf-evolve-${wf().name}`}
                            onPress={() =>
                              openEvolveDialog({
                                workspaceId: getActiveWorkspaceId(),
                                workflowName: wf().name,
                              })
                            }
                          />
                          <IconButton
                            icon="activity"
                            size="sm"
                            label={L("Run history", "运行记录")}
                            testID={`wf-runs-${wf().name}`}
                            onPress={() => void openWorkflowRunHistory(wf().name)}
                          />
                          <IconButton
                            icon="trash"
                            size="sm"
                            label={L("Delete", "删除")}
                            testID={`wf-delete-${wf().name}`}
                            onPress={() => void handleDeleteWorkflow(wf())}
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
                                testID={`wf-more-${wf().name}`}
                              />
                            }
                          >
                            <>
                              <MenuRow
                                icon="history"
                                label={L("Revisions…", "修订历史…")}
                                testID={`wf-revisions-${wf().name}`}
                                onSelect={() =>
                                  openRevisionsDialog({
                                    workspaceId: getActiveWorkspaceId(),
                                    workflowName: wf().name,
                                  })
                                }
                              />
                              <MenuRow
                                icon="copy"
                                label={L("Duplicate", "复制工作流")}
                                testID={`wf-duplicate-${wf().name}`}
                                onSelect={() => void handleDuplicateWorkflow(wf())}
                              />
                              <MenuRow
                                icon="bookmark"
                                label={L("Save as template", "存为模板")}
                                testID={`wf-save-template-${wf().name}`}
                                onSelect={() =>
                                  void props.onOpenSaveTemplate({
                                    name: wf().name,
                                    description: wf().description,
                                  })
                                }
                              />
                            </>
                          </DropdownMenu>
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
            </If>
          </If>
        </Column>
      </Scroll>

      <PageBar
        testID="workflows-directory-page-bar"
        floating
        scrolled={isScrolled()}
        title={L("Workflows", "工作流")}
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <>
          <Button
            size="sm"
            variant="outline"
            icon="history"
            label={L("Revisions", "修订历史")}
            testID="wf-dir-revisions-btn"
            onPress={() => openRevisionsDialog({ workspaceId: getActiveWorkspaceId() })}
          />
          <Button
            size="sm"
            variant="primary"
            icon="plus"
            label={L("New workflow", "新建工作流")}
            testID="new-workflow-btn"
            onPress={props.onOpenNewWorkflow}
          />
        </>
      </PageBar>
    </View>
  );
}
