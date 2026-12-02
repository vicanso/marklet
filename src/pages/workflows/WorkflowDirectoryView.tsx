import { Scroll, signal, Text, View } from "nsh";
import {
  buildPayloadFromSchemaValues,
  initSchemaFormValues,
} from "../../components/SchemaInputForm";
import { TokenBudgetBadge } from "../../components/TokenBudgetView";
import { L } from "../../lib/i18n";
import { getUiDensity } from "../../lib/preferences";
import { applyTemplateName } from "../../lib/workflowTemplates";
import {
  closeWorkflowEditor,
  createWorkflow,
  deleteWorkflow,
  getActiveWorkspaceId,
  getSelectedWorkflowName,
  getWorkflowDetail,
  getWorkflows,
  isSidebarOpen,
  isWorkflowEditorOpen,
  openWorkflow,
  openWorkflowEditor,
  setSidebarOpen,
  startWorkflowRun,
} from "../../store/appStore";
import type { WorkflowSummary } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  Column,
  colors,
  confirmDestructiveAction,
  corner,
  duration,
  Empty,
  fill,
  Icon,
  IconButton,
  mono,
  PageBar,
  press,
  pushToast,
  SearchField,
} from "../../ui";

export interface WorkflowDirectoryViewProps {
  onOpenNewWorkflow: () => void;
  onOpenSaveTemplate: (source: {
    name: string;
    description?: string | null;
    markdown?: string;
  }) => Promise<void> | void;
}

export function WorkflowDirectoryView(props: WorkflowDirectoryViewProps) {
  const searchQuery = signal("");
  const isCompact = () => getUiDensity() === "compact";

  const filteredWorkflows = () => {
    const q = searchQuery().trim().toLowerCase();
    const all = getWorkflows();
    if (!q) return all;
    return all.filter(
      (w) =>
        w.name.toLowerCase().includes(q) ||
        (w.description ?? "").toLowerCase().includes(q) ||
        (w.model ?? "").toLowerCase().includes(q),
    );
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
      const nextMd = applyTemplateName(sourceRaw, copyName);
      await createWorkflow(copyName, nextMd);
    } catch (err) {
      pushToast({
        title: L("Failed to duplicate workflow", "复制工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const handleDeleteWorkflow = async (wfName: string) => {
    const ok = await confirmDestructiveAction({
      title: L(`Delete "${wfName}"?`, `确认删除「${wfName}」？`),
      description: L(
        `This permanently removes workflows/${wfName}.md from the workspace.`,
        `此操作将从工作区永久删除 workflows/${wfName}.md 文件。`,
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!ok) return;
    try {
      await deleteWorkflow(wfName);
      if (getSelectedWorkflowName() === wfName && isWorkflowEditorOpen()) {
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
    <>
      <PageBar
        title={L("Workflows", "工作流")}
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <Button
          size="sm"
          variant="primary"
          icon="plus"
          label={L("New workflow", "新建工作流")}
          testID="new-workflow-btn"
          onPress={props.onOpenNewWorkflow}
        />
      </PageBar>

      <Scroll style={{ flex: 1 }}>
        <Column gap={14}>
          <If when={getWorkflows().length > 0}>
            <SearchField
              testID="wf-search-input"
              value={searchQuery()}
              placeholder={L(
                "Search workflows by name, description, or model…",
                "按名称、描述或模型筛选工作流…",
              )}
              clearLabel={L("Clear search", "清空搜索")}
              onChange={(val) => searchQuery.set(val)}
              onSubmit={() => {}}
              onClear={() => searchQuery.set("")}
            />
          </If>

          <If
            when={getWorkflows().length > 0}
            else={
              <Empty
                icon="workflow"
                title={L("No workflows found", "暂无工作流")}
                description={L(
                  "Create a declarative Markdown workflow file under workflows/.",
                  "在 workflows/ 目录下创建声明式 Markdown 工作流文件。",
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
                  icon="search"
                  title={L("No matching workflows", "没有匹配的工作流")}
                  description={L(
                    "Try another keyword or clear the filter.",
                    "尝试更换关键词或清空搜索条件。",
                  )}
                  action={
                    <Button
                      size="sm"
                      variant="outline"
                      label={L("Clear search", "清空筛选")}
                      onPress={() => searchQuery.set("")}
                    />
                  }
                />
              }
            >
              <View style={{ gap: isCompact() ? 1 : 2 }}>
                <Each of={filteredWorkflows()} key={(w) => w.file_name}>
                  {(wf) => (
                    <View
                      hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                      style={{
                        minHeight: isCompact() ? 44 : 54,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 8,
                        paddingHorizontal: 10,
                        paddingVertical: isCompact() ? 6 : 8,
                        borderRadius: corner.item,
                        borderCurve: "continuous",
                        transitionProperty: "background-color",
                        transitionDuration: duration.settle,
                        transitionTimingFunction: "ease-out",
                      }}
                    >
                      {/* Main row pressable — sibling to action IconButtons (never nested) */}
                      <View
                        role="button"
                        testID={`workflow-item-${wf().name}`}
                        accessibilityLabel={wf().name}
                        onPress={() => void openWorkflowEditor(wf().name)}
                        activeStyle={{ transform: [{ scale: press.row }] }}
                        style={{
                          flex: 1,
                          minWidth: 0,
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 12,
                          paddingVertical: 2,
                          paddingHorizontal: 2,
                          transitionProperty: "transform",
                          transitionDuration: duration.settle,
                        }}
                      >
                        <Icon name="document" size={17} tint={colors.muted} />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: isCompact() ? 13.5 : 14.5,
                              fontWeight: "500",
                              color: colors.text,
                              numberOfLines: 1,
                            }}
                          >
                            {wf().name}
                          </Text>
                          <If when={Boolean(wf().description)}>
                            <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 1 }}>
                              {wf().description!}
                            </Text>
                          </If>
                        </View>
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            flexShrink: 0,
                          }}
                        >
                          <If when={Boolean(wf().schedule?.enabled)}>
                            <Badge size="sm" variant="info" label={wf().schedule!.expression} />
                          </If>
                          <TokenBudgetBadge
                            status={wf().token_budget_status}
                            testID={`wf-list-budget-${wf().name}`}
                          />
                          <Text
                            style={{
                              fontSize: 12.5,
                              color: colors.faint,
                              fontVariant: ["tabular-nums"],
                            }}
                          >
                            {L(
                              `${wf().model || "default"} · ${wf().step_count} steps`,
                              `${wf().model || "默认模型"} · ${wf().step_count} 步`,
                            )}
                          </Text>
                          <Badge
                            variant={wf().error_count > 0 ? "danger" : "neutral"}
                            label={
                              wf().error_count > 0
                                ? L(`${wf().error_count} errors`, `${wf().error_count} 处错误`)
                                : L("valid", "已就绪")
                            }
                          />
                        </View>
                      </View>

                      {/* Quick Row Actions (sibling views) */}
                      <View
                        style={{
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
                          icon="copy"
                          size="sm"
                          label={L("Duplicate", "复制工作流")}
                          testID={`wf-duplicate-${wf().name}`}
                          onPress={() => void handleDuplicateWorkflow(wf())}
                        />
                        <IconButton
                          icon="bookmark"
                          size="sm"
                          label={L("Save as template", "存为模板")}
                          testID={`wf-save-template-${wf().name}`}
                          onPress={() =>
                            void props.onOpenSaveTemplate({
                              name: wf().name,
                              description: wf().description,
                            })
                          }
                        />
                        <IconButton
                          icon="trash"
                          size="sm"
                          label={L("Delete", "删除")}
                          testID={`wf-delete-${wf().name}`}
                          onPress={() => void handleDeleteWorkflow(wf().name)}
                        />
                      </View>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </If>
        </Column>
      </Scroll>
    </>
  );
}
