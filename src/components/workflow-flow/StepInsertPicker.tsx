import { effect, keymap, platform, reduceMotion, Scroll, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { stepTypeLabel } from "../../lib/workflowI18n";
import type { EditableWorkflowDoc } from "../../lib/workflowSerializer";
import type { StepDefinition, UnifiedToolInfo, WorkflowSummary } from "../../store/types";
import {
  alpha,
  Badge,
  cardEdge,
  colors,
  corner,
  duration,
  fill,
  focusRing,
  Icon,
  type IconName,
  mono,
  Popover,
  press,
  SearchField,
  Separator,
  spring,
  springTiming,
  tints,
} from "../../ui";
import {
  connectionNameOfTool,
  createStepDefinition,
  isBuiltinTool,
  isCustomWorkspaceTool,
  mcpServerOfTool,
} from "../workflow-builder/helpers";
import { createLoopEvaluatePattern } from "./flowGeometry";
import {
  type CreatedStepsPayload,
  isWorkflowStepDragPayload,
  type WorkflowStepDragPayload,
} from "./types";

export interface StepInsertPickerProps {
  insertIndex: number;
  doc: EditableWorkflowDoc;
  tools?: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  variant?: "between" | "end" | "empty";
  anchorStepId?: string;
  compactTrigger?: boolean;
  triggerText?: string;
  triggerLabel?: string;
  testIDOverride?: string;
  onInsert: (insertIndex: number, created: CreatedStepsPayload) => void;
}

interface PickerItem {
  id: string;
  testID: string;
  title: string;
  subtitle: string;
  icon: IconName;
  badge?: string;
  monoMeta?: string;
  keywords: string;
  onPick: () => void;
}

function toolSourceTag(t: UnifiedToolInfo): string {
  const conn = connectionNameOfTool(t);
  if (conn) return conn;
  const mcp = mcpServerOfTool(t);
  if (mcp) return `MCP · ${mcp}`;
  if (isCustomWorkspaceTool(t)) return L("Custom", "自定义");
  if (isBuiltinTool(t)) return L("Built-in", "内置");
  if (typeof t.source === "object" && t.source && "workflow" in t.source) {
    return L("Workflow", "工作流");
  }
  return L("Tool", "工具");
}

function toolPriority(t: UnifiedToolInfo): number {
  if (isCustomWorkspaceTool(t)) return 0;
  if (connectionNameOfTool(t)) return 1;
  if (mcpServerOfTool(t)) return 2;
  if (!isBuiltinTool(t)) return 3;
  return 4;
}

/**
 * Unified `"+"` insertion button opening a searchable Popover with Actions (including
 * 1-click workspace/connection tools), Controls (Branch/End), and Common Patterns (`Loop evaluate`).
 */
export function StepInsertPicker(props: StepInsertPickerProps) {
  const open = signal(false);
  const hovered = signal(false);
  const query = signal("");
  const highlightedIdx = signal(0);
  const isTouchDevice = platform.os === "ios" || platform.os === "android";

  const workflowNames = () =>
    (props.workflows ?? [])
      .map((w) => w.name)
      .filter((n) => n !== props.doc.name);

  const anchorStepIndex = () => {
    if (props.anchorStepId) {
      const found = props.doc.steps.findIndex((s) => s.id === props.anchorStepId);
      if (found >= 0) return found;
    }
    return props.insertIndex > 0 ? props.insertIndex - 1 : undefined;
  };

  const commitCreated = (created: CreatedStepsPayload) => {
    open.set(false);
    query.set("");
    props.onInsert(props.insertIndex, created);
  };

  const pickKind = (kind: StepDefinition["type"]) => {
    const created = createStepDefinition(kind, props.doc.steps, {
      tools: props.tools,
      workflowNames: workflowNames(),
      anchorStepIndex: anchorStepIndex(),
    });
    commitCreated(created);
  };

  const pickSpecificTool = (tool: UnifiedToolInfo) => {
    const created = createStepDefinition("tool", props.doc.steps, {
      tools: props.tools,
      workflowNames: workflowNames(),
      anchorStepIndex: anchorStepIndex(),
      toolName: tool.name,
      title: tool.display_name?.trim() || undefined,
    });
    commitCreated(created);
  };

  const pickLoopEvaluate = () => {
    const created = createLoopEvaluatePattern(props.doc.steps, props.insertIndex, {
      evalTitle: L("Evaluate progress", "评估当前进展"),
      branchTitle: L("Check if conclusive", "判断是否已有结论"),
      summaryTitle: L("Summarize conclusion", "汇总最终结论"),
    });
    commitCreated(created);
  };

  const actionItems = (): PickerItem[] => [
    {
      id: "action:llm",
      testID: "wf-insert-pick-llm",
      title: stepTypeLabel("llm"),
      subtitle: L("Model prompt & structured output", "模型推理、工具调用与结构化输出"),
      icon: "bot",
      keywords: "llm ai model prompt generate 处理 推理 模型",
      onPick: () => pickKind("llm"),
    },
    {
      id: "action:tool",
      testID: "wf-insert-pick-tool",
      title: stepTypeLabel("tool"),
      subtitle: L("Invoke a workspace, connection, or MCP tool", "调用工作区、连接或 MCP 工具"),
      icon: "tools",
      keywords: "tool function call sql http ts bash 工具 调用",
      onPick: () => pickKind("tool"),
    },
    {
      id: "action:workflow",
      testID: "wf-insert-pick-workflow",
      title: stepTypeLabel("workflow"),
      subtitle: L("Run another workflow as a sub-workflow call", "作为上游调用执行另一条工作流"),
      icon: "workflow",
      keywords: "workflow subworkflow call 工作流 调用",
      onPick: () => pickKind("workflow"),
    },
    {
      id: "action:input",
      testID: "wf-insert-pick-input",
      title: stepTypeLabel("input"),
      subtitle: L("Pause run to collect human form input", "暂停运行并收集人工填写的表单"),
      icon: "edit",
      keywords: "human input form review approval 人工 输入 表单",
      onPick: () => pickKind("input"),
    },
  ];

  const controlItems = (): PickerItem[] => [
    {
      id: "control:branch",
      testID: "wf-insert-pick-branch",
      title: stepTypeLabel("branch"),
      subtitle: L("Route execution based on an expression", "按条件表达式分流到不同步骤"),
      icon: "branch",
      keywords: "branch condition route case 分支 条件 路由",
      onPick: () => pickKind("branch"),
    },
    {
      id: "control:end",
      testID: "wf-insert-pick-end",
      title: stepTypeLabel("end"),
      subtitle: L("Finish the run with a declared result", "立即结束运行并输出预设结果"),
      icon: "stop-circle",
      keywords: "end stop finish return 结束 运行",
      onPick: () => pickKind("end"),
    },
  ];

  const patternItems = (): PickerItem[] => [
    {
      id: "pattern:loop-eval",
      testID: "wf-insert-pick-pattern-loop-eval",
      title: L("Loop evaluate", "循环评估"),
      subtitle: L(
        "Evaluate progress + branch + loop back (max 3 rounds)",
        "插入评估步骤 + 条件分支 + 循环返回（预设最多 3 轮与兜底去向）",
      ),
      icon: "refresh",
      badge: L("Pattern", "常用模式"),
      keywords: "loop evaluate retry rounds budget 循环 评估 重试",
      onPick: pickLoopEvaluate,
    },
  ];

  const sortedTools = () =>
    [...(props.tools ?? [])].sort(
      (a, b) => toolPriority(a) - toolPriority(b) || a.name.localeCompare(b.name),
    );

  const filterByQuery = <T,>(items: T[], textOf: (item: T) => string): T[] => {
    const q = query().trim().toLowerCase();
    if (!q) return items;
    const terms = q.split(/\s+/).filter(Boolean);
    return items.filter((item) => {
      const hay = textOf(item).toLowerCase();
      return terms.every((t) => hay.includes(t));
    });
  };

  const filteredActions = () =>
    filterByQuery(actionItems(), (it) => `${it.title} ${it.subtitle} ${it.keywords}`);

  const filteredControls = () =>
    filterByQuery(controlItems(), (it) => `${it.title} ${it.subtitle} ${it.keywords}`);

  const filteredPatterns = () =>
    filterByQuery(patternItems(), (it) => `${it.title} ${it.subtitle} ${it.keywords}`);

  const filteredTools = () => {
    const matching = filterByQuery(
      sortedTools(),
      (t) => `${t.name} ${t.display_name ?? ""} ${t.description ?? ""} ${toolSourceTag(t)}`,
    );
    return query().trim() ? matching : matching.slice(0, 8);
  };

  const totalMatches = () =>
    filteredActions().length +
    filteredControls().length +
    filteredPatterns().length +
    filteredTools().length;

  const selectableEntries = (): { id: string; onPick: () => void }[] => [
    ...filteredActions().map((it) => ({ id: it.id, onPick: it.onPick })),
    ...filteredTools().map((t) => ({ id: `tool:${t.name}`, onPick: () => pickSpecificTool(t) })),
    ...filteredControls().map((it) => ({ id: it.id, onPick: it.onPick })),
    ...filteredPatterns().map((it) => ({ id: it.id, onPick: it.onPick })),
  ];

  const safeHighlightIdx = () => {
    const count = selectableEntries().length;
    if (count === 0) return -1;
    return Math.max(0, Math.min(highlightedIdx(), count - 1));
  };

  const activeEntryId = () => {
    const idx = safeHighlightIdx();
    const list = selectableEntries();
    return idx >= 0 ? list[idx]?.id ?? null : null;
  };

  const pickHighlightedMatch = () => {
    const idx = safeHighlightIdx();
    const list = selectableEntries();
    const target = idx >= 0 ? list[idx] : list[0];
    target?.onPick();
  };

  effect(() => {
    if (!open()) return;
    return keymap.bind(
      {
        down: () => {
          const count = selectableEntries().length;
          if (count === 0) return;
          highlightedIdx.set((safeHighlightIdx() + 1) % count);
        },
        up: () => {
          const count = selectableEntries().length;
          if (count === 0) return;
          highlightedIdx.set((safeHighlightIdx() - 1 + count) % count);
        },
      },
      { when: "always", repeat: true },
    );
  });

  const isTerminalSlot = () =>
    props.variant === "end" || props.variant === "empty";

  const triggerLabel = () =>
    props.triggerLabel ??
    (props.variant === "empty"
      ? L("Add first step", "添加第一个步骤")
      : props.variant === "end"
        ? L("Add step", "添加步骤")
        : L(`Insert step at #${props.insertIndex + 1}`, `在第 ${props.insertIndex + 1} 步前插入`));

  const triggerTestID = () =>
    props.testIDOverride ?? `wf-insert-at-${props.insertIndex}`;
  const popoverTestID = () =>
    props.testIDOverride
      ? `${props.testIDOverride}-popover`
      : `wf-insert-popover-${props.insertIndex}`;
  const searchTestID = () =>
    props.testIDOverride
      ? `${props.testIDOverride}-search`
      : `wf-insert-search-${props.insertIndex}`;

  const renderGroupRow = (item: () => PickerItem) => {
    const highlighted = () => activeEntryId() === item().id;
    return (
      <View
        role="button"
        testID={item().testID}
        accessibilityLabel={item().title}
        accessibilityState={{ selected: highlighted() }}
        onPress={() => item().onPick()}
        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
        activeStyle={
          reduceMotion()
            ? { backgroundColor: alpha(colors.text, fill.ghostPress) }
            : {
                backgroundColor: alpha(colors.text, fill.ghostPress),
                transform: [{ scale: press.row }],
              }
        }
        focusStyle={focusRing()}
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 10,
          paddingHorizontal: 8,
          paddingVertical: 7,
          borderRadius: corner.icon,
          borderCurve: "continuous",
          backgroundColor: highlighted() ? alpha(colors.text, fill.ghostHover) : "transparent",
          transitionProperty: reduceMotion()
            ? "background-color"
            : "background-color, transform",
          transitionDuration: duration.press,
          transitionTimingFunction: reduceMotion()
            ? "ease-out"
            : springTiming(spring.press),
        }}
      >
      <View
        style={{
          width: 26,
          height: 26,
          borderRadius: corner.icon,
          borderCurve: "continuous",
          backgroundColor: alpha(colors.text, fill.rest),
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
        }}
      >
        <Icon name={item().icon} size={14} tint={colors.text} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
            {item().title}
          </Text>
          <If when={Boolean(item().badge)}>
            <Badge size="sm" variant="info" label={item().badge!} />
          </If>
        </View>
        <Text style={{ fontSize: 11.5, color: colors.muted, numberOfLines: 1 }}>
          {item().subtitle}
        </Text>
      </View>
    </View>
    );
  };

  return (
    <Popover
      open={open()}
      onOpenChange={(next) => {
        open.set(next);
        highlightedIdx.set(0);
        if (!next) query.set("");
      }}
      placement="bottom"
      align="center"
      minWidth={330}
      maxWidth={400}
      padding={8}
      testID={popoverTestID()}
      accessibilityLabel={L("Insert workflow step", "插入工作流步骤")}
      trigger={
        <View
          role="button"
          testID={triggerTestID()}
          accessibilityLabel={triggerLabel()}
          accessibilityState={{ expanded: open() }}
          onMouseEnter={() => hovered.set(true)}
          onMouseLeave={() => hovered.set(false)}
          hoverStyle={{ backgroundColor: tints.info, borderColor: alpha(colors.info, 0.45) }}
          activeStyle={
            reduceMotion()
              ? {
                  backgroundColor: tints.info,
                  borderColor: alpha(colors.info, 0.55),
                  opacity: 0.9,
                }
              : {
                  backgroundColor: tints.info,
                  transform: [{ scale: press.control }],
                }
          }
          focusStyle={focusRing()}
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            gap: 5,
            minWidth: props.compactTrigger && !props.triggerText ? 20 : 24,
            height: props.compactTrigger ? 22 : isTerminalSlot() ? 28 : 22,
            paddingHorizontal: props.triggerText
              ? 8
              : props.compactTrigger
                ? 5
                : isTerminalSlot()
                  ? 10
                  : 8,
            borderRadius: isTerminalSlot() ? corner.control : corner.icon,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: open()
              ? alpha(colors.info, 0.5)
              : isTerminalSlot()
                ? cardEdge()
                : hovered()
                  ? alpha(colors.text, 0.22)
                  : alpha(colors.text, 0.12),
            backgroundColor: open()
              ? tints.info
              : isTerminalSlot()
                ? colors.surface
                : colors.background,
            opacity: open() || hovered() || isTerminalSlot() ? 1 : 0.78,
            transitionProperty: reduceMotion()
              ? "opacity, background-color, border-color"
              : "opacity, background-color, border-color, transform",
            transitionDuration: duration.press,
            transitionTimingFunction: reduceMotion()
              ? "ease-out"
              : springTiming(spring.press),
          }}
        >
          <Icon
            name="plus"
            size={props.compactTrigger ? 11 : 12}
            tint={open() || hovered() ? colors.info : colors.muted}
          />
          <If when={Boolean(isTerminalSlot() || props.triggerText)}>
            <Text
              style={{
                fontSize: props.triggerText ? 11.5 : 12,
                fontWeight: "500",
                color: open() || hovered() ? colors.info : colors.muted,
              }}
            >
              {props.triggerText ??
                (props.variant === "empty"
                  ? L("Add first step", "添加第一个步骤")
                  : L("Add step", "添加步骤"))}
            </Text>
          </If>
        </View>
      }
    >
      <View style={{ gap: 8 }}>
        <SearchField
          testID={searchTestID()}
          autoFocus={!isTouchDevice}
          value={query()}
          onChange={(v) => {
            query.set(v);
            highlightedIdx.set(0);
          }}
          onSubmit={pickHighlightedMatch}
          onClear={() => {
            query.set("");
            highlightedIdx.set(0);
          }}
          placeholder={L("Search steps, tools, patterns…", "搜索步骤、工具或模式…")}
          clearLabel={L("Clear search", "清空搜索")}
        />

        <Scroll style={{ maxHeight: 340 }}>
          <View style={{ gap: 10, paddingVertical: 2 }}>
            <If
              when={totalMatches() > 0}
              else={
                <View style={{ paddingVertical: 18, alignItems: "center", gap: 4 }}>
                  <Text style={{ fontSize: 13, color: colors.muted }}>
                    {L("No matching steps or tools", "未找到匹配的步骤或工具")}
                  </Text>
                </View>
              }
            >
              <If when={filteredActions().length > 0}>
                <View style={{ gap: 2 }}>
                  <Text
                    style={{
                      paddingHorizontal: 8,
                      paddingBottom: 2,
                      fontSize: 11,
                      fontWeight: "600",
                      color: colors.faint,
                    }}
                  >
                    {L("Actions", "执行动作")}
                  </Text>
                  <Each of={filteredActions()} key={(it) => it.id}>
                    {(it) => renderGroupRow(it)}
                  </Each>
                </View>
              </If>

              <If when={filteredTools().length > 0}>
                <View style={{ gap: 2 }}>
                  <Separator />
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      paddingHorizontal: 8,
                      paddingTop: 4,
                      paddingBottom: 2,
                    }}
                  >
                    <Text style={{ fontSize: 11, fontWeight: "600", color: colors.faint }}>
                      {L("Workspace & Connection Tools", "快速绑定工具")}
                    </Text>
                    <If when={!query().trim() && (props.tools?.length ?? 0) > 8}>
                      <Text style={{ fontSize: 11, color: colors.faint }}>
                        {L(
                          `Type to search ${props.tools!.length}`,
                          `输入搜索全部 ${props.tools!.length} 项`,
                        )}
                      </Text>
                    </If>
                  </View>
                  <Each of={filteredTools()} key={(t) => t.name}>
                    {(t) => {
                      const highlighted = () => activeEntryId() === `tool:${t().name}`;
                      return (
                      <View
                        role="button"
                        testID={`wf-insert-pick-tool-${t().name}`}
                        accessibilityLabel={t().display_name?.trim() || t().name}
                        accessibilityState={{ selected: highlighted() }}
                        onPress={() => pickSpecificTool(t())}
                        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
                        activeStyle={
                          reduceMotion()
                            ? { backgroundColor: alpha(colors.text, fill.ghostPress) }
                            : {
                                backgroundColor: alpha(colors.text, fill.ghostPress),
                                transform: [{ scale: press.row }],
                              }
                        }
                        focusStyle={focusRing()}
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 8,
                          paddingHorizontal: 8,
                          paddingVertical: 6,
                          borderRadius: corner.icon,
                          borderCurve: "continuous",
                          backgroundColor: highlighted() ? alpha(colors.text, fill.ghostHover) : "transparent",
                          transitionProperty: reduceMotion()
                            ? "background-color"
                            : "background-color, transform",
                          transitionDuration: duration.press,
                          transitionTimingFunction: reduceMotion()
                            ? "ease-out"
                            : springTiming(spring.press),
                        }}
                      >
                        <Icon name="plug" size={13} tint={colors.muted} />
                        <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, minWidth: 0 }}>
                            <Text
                              style={{
                                flexShrink: 1,
                                minWidth: 0,
                                fontSize: 12.5,
                                fontWeight: "500",
                                color: colors.text,
                                numberOfLines: 1,
                              }}
                            >
                              {t().display_name?.trim() || t().name}
                            </Text>
                            <If when={Boolean(t().display_name?.trim()) && t().display_name !== t().name}>
                              <Text
                                style={{
                                  flexShrink: 2,
                                  minWidth: 0,
                                  fontFamily: mono,
                                  fontSize: 11,
                                  color: colors.faint,
                                  numberOfLines: 1,
                                }}
                              >
                                {t().name}
                              </Text>
                            </If>
                          </View>
                          <If when={Boolean(t().description?.trim())}>
                            <Text style={{ fontSize: 11, color: colors.muted, numberOfLines: 1 }}>
                              {t().description}
                            </Text>
                          </If>
                        </View>
                        <View style={{ flexShrink: 0 }}>
                          <Badge size="sm" variant="neutral" label={toolSourceTag(t())} />
                        </View>
                      </View>
                      );
                    }}
                  </Each>
                </View>
              </If>

              <If when={filteredControls().length > 0}>
                <View style={{ gap: 2 }}>
                  <Separator />
                  <Text
                    style={{
                      paddingHorizontal: 8,
                      paddingTop: 4,
                      paddingBottom: 2,
                      fontSize: 11,
                      fontWeight: "600",
                      color: colors.faint,
                    }}
                  >
                    {L("Controls", "流程控制")}
                  </Text>
                  <Each of={filteredControls()} key={(it) => it.id}>
                    {(it) => renderGroupRow(it)}
                  </Each>
                </View>
              </If>

              <If when={filteredPatterns().length > 0}>
                <View style={{ gap: 2 }}>
                  <Separator />
                  <Text
                    style={{
                      paddingHorizontal: 8,
                      paddingTop: 4,
                      paddingBottom: 2,
                      fontSize: 11,
                      fontWeight: "600",
                      color: colors.faint,
                    }}
                  >
                    {L("Common Patterns", "常用编排模式")}
                  </Text>
                  <Each of={filteredPatterns()} key={(it) => it.id}>
                    {(it) => renderGroupRow(it)}
                  </Each>
                </View>
              </If>
            </If>
          </View>
        </Scroll>
      </View>
    </Popover>
  );
}

export interface FlowInsertionSlotProps {
  insertIndex: number;
  variant: "between" | "end" | "empty";
  readOnly?: boolean;
  compact?: boolean;
  taken?: boolean;
  anchorStepId?: string;
  testIDOverride?: string;
  slotTestID?: string;
  doc: EditableWorkflowDoc;
  tools?: UnifiedToolInfo[];
  workflows?: WorkflowSummary[];
  onInsert: (insertIndex: number, created: CreatedStepsPayload) => void;
  canDropStep?: (payload: WorkflowStepDragPayload) => boolean;
  onDropStep?: (payload: WorkflowStepDragPayload) => void;
}

/**
 * Reactive spine insertion slot rendering a quiet connector line in read-only replay
 * and an expandable `"+"` trigger button + native drag-drop target in authoring mode.
 */
export function FlowInsertionSlot(props: FlowInsertionSlotProps) {
  const dragOver = signal(false);
  const acceptsDrop = (value: unknown): boolean => {
    if (props.readOnly || !props.onDropStep) return false;
    if (!isWorkflowStepDragPayload(value)) return false;
    return props.canDropStep ? props.canDropStep(value) : true;
  };

  return (
    <View
      testID={props.slotTestID}
      canDrop={props.onDropStep && !props.readOnly ? acceptsDrop : undefined}
      onDragEnter={() => dragOver.set(true)}
      onDragLeave={() => dragOver.set(false)}
      onDrop={({ value }) => {
        dragOver.set(false);
        if (isWorkflowStepDragPayload(value)) {
          props.onDropStep?.(value);
        }
      }}
      style={{
        alignItems: "center",
        justifyContent: "center",
        minHeight: props.readOnly
          ? props.compact
            ? 8
            : 10
          : props.variant === "between"
            ? 24
            : 34,
        borderRadius: corner.icon,
        borderCurve: "continuous",
        backgroundColor: dragOver() ? alpha(colors.info, 0.14) : "transparent",
        transitionProperty: "background-color",
        transitionDuration: duration.quick,
      }}
    >
      <If
        when={!props.readOnly}
        else={
          <View
            style={{
              width: 2,
              flex: 1,
              backgroundColor: props.taken ? alpha(colors.up, 0.45) : alpha(colors.text, 0.12),
            }}
          />
        }
      >
        <View
          style={{
            width: "100%",
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            gap: 8,
            paddingVertical: dragOver() ? 4 : 2,
            paddingHorizontal: dragOver() ? 4 : 0,
          }}
        >
          <If when={props.variant === "between" || dragOver()}>
            <View
              style={{
                flex: 1,
                height: dragOver() ? 2 : 1,
                borderRadius: 1,
                backgroundColor: dragOver() ? colors.info : alpha(colors.text, 0.06),
              }}
            />
          </If>
          <StepInsertPicker
            insertIndex={props.insertIndex}
            doc={props.doc}
            tools={props.tools}
            workflows={props.workflows}
            variant={props.variant}
            anchorStepId={props.anchorStepId}
            testIDOverride={props.testIDOverride}
            onInsert={(idx, created) => props.onInsert(idx, created)}
          />
          <If when={props.variant === "between" || dragOver()}>
            <View
              style={{
                flex: 1,
                height: dragOver() ? 2 : 1,
                borderRadius: 1,
                backgroundColor: dragOver() ? colors.info : alpha(colors.text, 0.06),
              }}
            />
          </If>
        </View>
      </If>
    </View>
  );
}
