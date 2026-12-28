import { platform, reduceMotion, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { createSteps, type EditableWorkflowDoc } from "../../lib/workflowDocument";
import { stepTypeLabel } from "../../lib/workflowI18n";
import type { StepDefinition, UnifiedToolInfo, WorkflowSummary } from "../../store/types";
import {
  ActionSurface,
  alpha,
  Badge,
  cardEdge,
  colors,
  CommandList,
  type CommandItem,
  corner,
  duration,
  fill,
  focusRing,
  Icon,
  type IconName,
  mono,
  Popover,
  press,
  spring,
  springTiming,
  tints,
} from "../../ui";
import {
  connectionNameOfTool,
  isBuiltinTool,
  isCustomWorkspaceTool,
  mcpServerOfTool,
} from "../workflow-builder/helpers";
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

type PickerEntry =
  | {
      kind: "step";
      id: string;
      group: string;
      item: PickerItem;
    }
  | {
      kind: "tool";
      id: string;
      testID: string;
      group: string;
      tool: UnifiedToolInfo;
      onPick: () => void;
    };

/**
 * Unified `"+"` insertion button opening a searchable Popover with Actions (including
 * 1-click workspace/connection tools), Controls (Branch/End), and Common Patterns (`Loop evaluate`).
 */
export function StepInsertPicker(props: StepInsertPickerProps) {
  const open = signal(false);
  const hovered = signal(false);
  const query = signal("");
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
    const created = createSteps(
      props.doc.steps,
      { kind, anchorStepIndex: anchorStepIndex() },
      { tools: props.tools, workflowNames: workflowNames() },
    );
    commitCreated(created);
  };

  const pickSpecificTool = (tool: UnifiedToolInfo) => {
    const created = createSteps(
      props.doc.steps,
      {
        kind: "tool",
        toolName: tool.name,
        title: tool.display_name?.trim() || undefined,
        anchorStepIndex: anchorStepIndex(),
      },
      { tools: props.tools, workflowNames: workflowNames() },
    );
    commitCreated(created);
  };

  const pickLoopEvaluate = () => {
    const created = createSteps(
      props.doc.steps,
      {
        kind: "loop_evaluate",
        insertIndex: props.insertIndex,
        labels: {
          evalTitle: L("Evaluate progress", "评估当前进展"),
          branchTitle: L("Check if conclusive", "判断是否已有结论"),
          summaryTitle: L("Summarize conclusion", "汇总最终结论"),
        },
      },
    );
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

  const pickerEntries = (): PickerEntry[] => {
    const actionsGroup = L("Actions", "执行动作");
    const controlsGroup = L("Controls", "流程控制");
    const patternsGroup = L("Common Patterns", "常用编排模式");
    const toolsGroup = L("Workspace & Connection Tools", "快速绑定工具");

    return [
      ...actionItems().map((item) => ({ kind: "step" as const, id: item.id, group: actionsGroup, item })),
      ...controlItems().map((item) => ({ kind: "step" as const, id: item.id, group: controlsGroup, item })),
      ...patternItems().map((item) => ({ kind: "step" as const, id: item.id, group: patternsGroup, item })),
      ...sortedTools().map((tool) => ({
        kind: "tool" as const,
        id: `tool:${tool.name}`,
        testID: `wf-insert-pick-tool-${tool.name}`,
        group: toolsGroup,
        tool,
        onPick: () => pickSpecificTool(tool),
      })),
    ];
  };

  const entryById = () => {
    const map = new Map<string, PickerEntry>();
    for (const entry of pickerEntries()) {
      map.set(entry.id, entry);
    }
    return map;
  };

  const commandItems = (): CommandItem[] =>
    pickerEntries().map((entry) => {
      if (entry.kind === "step") {
        const it = entry.item;
        return {
          id: entry.id,
          label: it.title,
          group: entry.group,
          keywords: [it.subtitle, it.keywords, ...(it.badge ? [it.badge] : [])],
        };
      }
      const t = entry.tool;
      const sourceTag = toolSourceTag(t);
      const displayName = t.display_name?.trim() || "";
      const desc = t.description?.trim() || "";
      return {
        id: entry.id,
        label: displayName || t.name,
        group: entry.group,
        keywords: [t.name, desc, sourceTag, `${t.name} ${displayName} ${desc} ${sourceTag}`],
      };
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

  return (
    <Popover
      open={open()}
      onOpenChange={(next) => {
        open.set(next);
        if (!next) query.set("");
      }}
      placement="bottom"
      align="center"
      minWidth={340}
      maxWidth={400}
      padding={0}
      testID={popoverTestID()}
      accessibilityLabel={L("Insert workflow step", "插入工作流步骤")}
      trigger={
        <ActionSurface
          testID={triggerTestID()}
          accessibilityLabel={triggerLabel()}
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
          <>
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
          </>
        </ActionSurface>
      }
    >
      <CommandList
        compact
        testID={searchTestID()}
        autoFocus={!isTouchDevice}
        query={query()}
        onQueryChange={(q) => query.set(q)}
        items={commandItems()}
        maxHeight={480}
        placeholder={L("Search steps, tools, patterns…", "搜索步骤、工具或模式…")}
        emptyText={L("No matching steps or tools", "未找到匹配的步骤或工具")}
        accessibilityLabel={L("Insert workflow step", "插入工作流步骤")}
        searchAccessibilityLabel={L("Search steps, tools, patterns", "搜索步骤、工具或模式")}
        onSelect={(id) => {
          const entry = entryById().get(id);
          if (!entry) return;
          if (entry.kind === "step") {
            entry.item.onPick();
          } else {
            entry.onPick();
          }
        }}
        onCancel={() => {
          open.set(false);
          query.set("");
        }}
        renderItem={(commandEntry) => {
          const entry = entryById().get(commandEntry.id);
          if (entry?.kind === "tool") {
            const t = entry.tool;
            return (
              <View
                testID={entry.testID}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 8,
                  paddingVertical: 6,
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
                      {t.display_name?.trim() || t.name}
                    </Text>
                    <If when={Boolean(t.display_name?.trim()) && t.display_name !== t.name}>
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
                        {t.name}
                      </Text>
                    </If>
                  </View>
                  <If when={Boolean(t.description?.trim())}>
                    <Text style={{ fontSize: 11, color: colors.muted, numberOfLines: 1 }}>
                      {t.description}
                    </Text>
                  </If>
                </View>
                <View style={{ flexShrink: 0 }}>
                  <Badge size="sm" variant="neutral" label={toolSourceTag(t)} />
                </View>
              </View>
            );
          }

          const it = entry?.kind === "step" ? entry.item : null;
          return (
            <View
              testID={it?.testID}
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 10,
                paddingHorizontal: 8,
                paddingVertical: 5,
              }}
            >
              <View
                style={{
                  width: 24,
                  height: 24,
                  borderRadius: corner.icon,
                  borderCurve: "continuous",
                  backgroundColor: alpha(colors.text, fill.rest),
                  alignItems: "center",
                  justifyContent: "center",
                  flexShrink: 0,
                }}
              >
                <Icon name={it?.icon ?? "tools"} size={13} tint={colors.text} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text, numberOfLines: 1 }}>
                    {it?.title ?? commandEntry.label}
                  </Text>
                  <If when={Boolean(it?.badge)}>
                    <Badge size="sm" variant="info" label={it!.badge!} />
                  </If>
                </View>
                <If when={Boolean(it?.subtitle)}>
                  <Text style={{ fontSize: 11.5, color: colors.muted, numberOfLines: 1 }}>
                    {it!.subtitle}
                  </Text>
                </If>
              </View>
            </View>
          );
        }}
      />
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
