import { reduceMotion, Scroll, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  type CustomWorkflowTemplate,
  getCustomTemplates,
  getUiDensity,
  removeCustomTemplate,
} from "../../lib/preferences";
import { modelReadinessSuffix, schedulePresetLabel } from "../../lib/workflowI18n";
import { isChatModel, isModelReady } from "../../lib/modelReadiness";
import { deriveWorkflowSlug, pickPreferredStarterTool } from "../../lib/workflowDocument";
import { useWorkbenchStore } from "../../store/workbenchStore";
import {
  ActionSurface,
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  Column,
  corner,
  duration,
  Empty,
  Field,
  fill,
  focusRing,
  Icon,
  IconButton,
  type IconName,
  Input,
  mono,
  PageBar,
  press,
  Segmented,
  SelectField,
  SettingsGroup,
  SettingsItem,
  spring,
  springTiming,
  Textarea,
  tints,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";
import { DataQaWizardSection } from "./DataQaWizardSection";

export type WorkflowGoalId =
  | "answer"
  | "data"
  | "investigate"
  | "schedule"
  | "trigger"
  | "blank"
  | "templates";

export interface WorkflowGoalDescriptor {
  id: WorkflowGoalId;
  testID: string;
  icon: IconName;
  titleEn: string;
  titleZh: string;
  summaryEn: string;
  summaryZh: string;
}

export const WORKFLOW_GOALS: readonly WorkflowGoalDescriptor[] = [
  {
    id: "answer",
    testID: "wf-goal-answer",
    icon: "sparkles",
    titleEn: "Answer a question",
    titleZh: "回答问题",
    summaryEn: "Single-step AI response from a user question.",
    summaryZh: "单步 AI 处理，直接理解并回答用户提问。",
  },
  {
    id: "data",
    testID: "wf-goal-data",
    icon: "search",
    titleEn: "Query data then answer",
    titleZh: "查数据再回答",
    summaryEn: "Look up databases, knowledge bases, or tools first, then synthesize an answer.",
    summaryZh: "先查询业务数据库、知识库或调用工具，再结合结果生成答复。",
  },
  {
    id: "investigate",
    testID: "wf-goal-investigate",
    icon: "refresh",
    titleEn: "Investigate in rounds until conclusive",
    titleZh: "多轮排查直到有结论",
    summaryEn: "Gather findings step by step, check sufficiency, and stop once conclusive or at the round cap.",
    summaryZh: "分轮收集线索并判断是否已有足够依据，不足时继续补充，达到上限后自动总结。",
  },
  {
    id: "schedule",
    testID: "wf-goal-schedule",
    icon: "calendar-clock",
    titleEn: "Run a script on a schedule",
    titleZh: "定时执行脚本",
    summaryEn: "Run a shell script, TypeScript, or existing tool automatically on a recurring cadence.",
    summaryZh: "按固定间隔或 Cron 计划自动执行脚本或已有工具。",
  },
  {
    id: "trigger",
    testID: "wf-goal-trigger",
    icon: "zap",
    titleEn: "React to external events",
    titleZh: "响应外部事件",
    summaryEn: "Start automatically when an inbound Webhook arrives or local files change.",
    summaryZh: "在收到外部 Webhook 请求或本地文件变动时自动触发运行。",
  },
  {
    id: "blank",
    testID: "wf-goal-blank",
    icon: "document",
    titleEn: "Start blank",
    titleZh: "从空白开始",
    summaryEn: "Clean minimal workflow ready to add your own steps.",
    summaryZh: "创建极简空白工作流，进入画布后自由添加步骤。",
  },
  {
    id: "templates",
    testID: "wf-goal-templates",
    icon: "bookmark",
    titleEn: "My templates",
    titleZh: "我的模板",
    summaryEn: "Reuse or manage workflow structures you saved earlier.",
    summaryZh: "选择或管理此前保存的自定义工作流模板。",
  },
];

export type DataGoalMode = "data_qa_assistant" | "tool_pipeline";
export type ScheduleTargetMode = "bash" | "ts" | "tool";
export type TriggerPresetMode = "webhook" | "file_watch";

const CHOOSER_SCHEDULE_PRESETS = [
  { expr: "every 1m", testID: "wf-chooser-sched-1m" },
  { expr: "every 5m", testID: "wf-chooser-sched-5m" },
  { expr: "every 15m", testID: "wf-chooser-sched-15m" },
  { expr: "every 1h", testID: "wf-chooser-sched-1h" },
  { expr: "0 9 * * *", testID: "wf-chooser-sched-daily" },
] as const;

export interface NewWorkflowChooserViewProps {
  goal: WorkflowGoalId;
  onChangeGoal: (goal: WorkflowGoalId) => void;
  title: string;
  onChangeTitle: (val: string) => void;
  dataMode: DataGoalMode;
  onChangeDataMode: (mode: DataGoalMode) => void;
  wizardSqlConnections: string[];
  wizardTablesByConn: Record<string, string[]>;
  wizardKnowledgeConnections: string[];
  onToggleWizardSqlConnection: (connName: string, checked: boolean) => void;
  onToggleWizardSqlTable: (connName: string, tableName: string, checked: boolean) => void;
  onToggleWizardKnowledgeConnection: (connName: string, checked: boolean) => void;
  scheduleExpression: string;
  onChangeScheduleExpression: (val: string) => void;
  scheduleTarget: ScheduleTargetMode;
  onChangeScheduleTarget: (target: ScheduleTargetMode) => void;
  scheduleBashCmd: string;
  onChangeScheduleBashCmd: (val: string) => void;
  scheduleTsCode: string;
  onChangeScheduleTsCode: (val: string) => void;
  scheduleToolName: string | null;
  onChangeScheduleToolName: (val: string | null) => void;
  triggerPreset: TriggerPresetMode;
  onChangeTriggerPreset: (preset: TriggerPresetMode) => void;
  triggerPaths: string;
  onChangeTriggerPaths: (val: string) => void;
  selectedCustomTemplateId: string | null;
  onChangeSelectedCustomTemplateId: (id: string | null) => void;
  selectedModel: string;
  onChangeSelectedModel: (val: string) => void;
  onOpenModelSettings: () => void;
  creating: boolean;
  onCancel: () => void;
  onCreate: () => void;
}

export function NewWorkflowChooserView(props: NewWorkflowChooserViewProps) {
  const store = useWorkbenchStore();
  const isCompact = () => getUiDensity() === "compact";

  const existingWorkflowNames = () => store.workflows.items().map((w) => w.name);

  const derivedSlug = () =>
    deriveWorkflowSlug(props.title.trim(), existingWorkflowNames());

  const workspaceDefaultChatModel = () => {
    const dm = store.catalog.defaultModel()?.trim();
    if (!dm) return null;
    const models = store.catalog.models();
    if (models.length === 0) return dm;
    const found = models.find((m) => m.name === dm);
    return found && isChatModel(found) ? dm : null;
  };

  const hasWorkspaceDefaultModel = () => Boolean(workspaceDefaultChatModel());

  const chatModelOptions = () => {
    const secs = store.catalog.secrets();
    return store.catalog.models()
      .filter(isChatModel)
      .map((m) => {
        const ready = isModelReady(m, secs);
        return {
          value: m.name,
          title: `${m.name} · ${modelReadinessSuffix(ready, m.provider === "mock")}`,
        };
      });
  };

  const sqlConnections = () => store.catalog.connections().filter((c) => c.kind === "sql");
  const knowledgeConnections = () =>
    store.catalog.connections().filter((c) => c.kind === "knowledge");

  const preferredPipelineTool = () => pickPreferredStarterTool(store.catalog.tools());

  const toolSelectOptions = () =>
    store.catalog.tools().map((t) => ({
      value: t.name,
      title: t.display_name ? `${t.display_name} (${t.name})` : t.name,
    }));

  const canCreate = () => {
    if (props.creating) return false;
    if (!props.title.trim()) return false;
    if (props.goal === "templates") {
      const id = props.selectedCustomTemplateId;
      return Boolean(id && getCustomTemplates().some((t) => t.id === id));
    }
    if (props.goal === "schedule") {
      if (!props.scheduleExpression.trim()) return false;
      if (props.scheduleTarget === "bash" && !props.scheduleBashCmd.trim()) return false;
      if (props.scheduleTarget === "ts" && !props.scheduleTsCode.trim()) return false;
      if (props.scheduleTarget === "tool" && !props.scheduleToolName?.trim()) return false;
    }
    return true;
  };

  const schedulePresetDisplay = (expr: string) =>
    expr === "0 9 * * *" ? L("Daily 09:00", "每天 09:00") : schedulePresetLabel(expr);

  return (
    <View testID="wf-new-chooser" style={{ flex: 1 }}>
      <PageBar
        title={L("New Workflow", "新建工作流")}
        back={{ label: L("Workflows", "工作流"), onPress: props.onCancel }}
        sidebarOpen={store.shell.sidebarOpen()}
        onOpenSidebar={() => store.shell.setSidebarOpen(true)}
      />

      <Scroll style={{ flex: 1 }}>
        <Column gap={20}>
          {/* 1. Goal Picker (7 author intents) */}
          <SettingsGroup
            title={L("What should this workflow do?", "你想让这条工作流完成什么？")}
            hint={L(
              "Pick a goal to start with the right structure. You can add or change steps anytime.",
              "按你的业务目标选择一个起点，创建后可随时在画布中增删或调整步骤。",
            )}
          >
            <View>
              <Each of={WORKFLOW_GOALS} key={(g) => g.id}>
                {(goal, idx) => {
                  const selected = () => props.goal === goal().id;
                  const tplCount = () =>
                    goal().id === "templates" ? getCustomTemplates().length : 0;
                  return (
                    <ActionSurface
                      testID={goal().testID}
                      accessibilityLabel={L(goal().titleEn, goal().titleZh)}
                      selected={selected()}
                      onPress={() => props.onChangeGoal(goal().id)}
                      hoverStyle={
                        selected()
                          ? undefined
                          : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                      }
                      activeStyle={
                        reduceMotion()
                          ? {
                              backgroundColor: selected()
                                ? tints.info
                                : alpha(colors.text, fill.ghostPress / 2),
                            }
                          : {
                              backgroundColor: selected()
                                ? tints.info
                                : alpha(colors.text, fill.ghostPress / 2),
                              transform: [{ scale: press.row }],
                            }
                      }
                      focusStyle={focusRing()}
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 12,
                        paddingHorizontal: isCompact() ? 12 : 16,
                        paddingVertical: isCompact() ? 9 : 11,
                        borderTopWidth: idx() === 0 ? 0 : 1,
                        borderTopColor: cardEdge(),
                        backgroundColor: selected() ? tints.info : "transparent",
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
                        <View
                          style={{
                            width: 30,
                            height: 30,
                            borderRadius: corner.icon,
                            borderCurve: "continuous",
                            alignItems: "center",
                            justifyContent: "center",
                            flexShrink: 0,
                            backgroundColor: selected()
                              ? alpha(colors.info, 0.16)
                              : alpha(colors.text, fill.rest),
                          }}
                        >
                          <Icon
                            name={goal().icon}
                            size={15}
                            tint={selected() ? colors.info : colors.muted}
                          />
                        </View>
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <View
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 8,
                              flexWrap: "wrap",
                            }}
                          >
                            <Text
                              style={{
                                fontSize: 14,
                                fontWeight: selected() ? "600" : "500",
                                color: colors.text,
                              }}
                            >
                              {L(goal().titleEn, goal().titleZh)}
                            </Text>
                            <If when={tplCount() > 0}>
                              <Badge
                                size="sm"
                                variant={selected() ? "info" : "neutral"}
                                label={String(tplCount())}
                              />
                            </If>
                          </View>
                          <Text style={{ fontSize: 12.5, color: colors.muted, numberOfLines: 2 }}>
                            {L(goal().summaryEn, goal().summaryZh)}
                          </Text>
                        </View>
                        <View style={{ width: 20, alignItems: "center", flexShrink: 0 }}>
                          <If when={selected()}>
                            <Icon name="check" size={16} tint={colors.info} />
                          </If>
                        </View>
                      </>
                    </ActionSurface>
                  );
                }}
              </Each>
            </View>
          </SettingsGroup>

          {/* 2A. Goal 2: Query data then answer (Data Q&A wizard vs Tool Pipeline) */}
          <If when={props.goal === "data"}>
            <SettingsGroup
              testID="wf-chooser-data-section"
              title={L("Choose how to gather data", "选择数据获取方式")}
              hint={L(
                "Use the Data Q&A assistant for databases & knowledge bases, or a Tool Pipeline for a single tool lookup.",
                "若查询 SQL 数据库或知识库，推荐使用「数据答疑助手」；若只需先调用一个工具再回答，可选「工具流水线」。",
              )}
            >
              <View style={{ padding: 14, gap: 12 }}>
                <Segmented
                  fill
                  size="small"
                  value={props.dataMode}
                  accessibilityLabel={L("Data query mode", "数据查询模式")}
                  options={[
                    {
                      value: "data_qa_assistant",
                      label: L("Data Q&A assistant", "数据答疑助手"),
                      testID: "wf-goal-data-qa",
                    },
                    {
                      value: "tool_pipeline",
                      label: L("Tool Pipeline", "工具流水线"),
                      testID: "wf-goal-data-pipeline",
                    },
                  ]}
                  onChange={props.onChangeDataMode}
                />

                <If
                  when={props.dataMode === "data_qa_assistant"}
                  else={
                    <View
                      style={{
                        padding: 12,
                        borderRadius: corner.field,
                        borderCurve: "continuous",
                        borderWidth: 1,
                        borderColor: cardEdge(),
                        backgroundColor: alpha(colors.text, 0.02),
                        gap: 4,
                      }}
                    >
                      <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                        {L(
                          "Two-step pipeline: fetch records, then summarize",
                          "两步结构：先查询数据，再归纳生成回答",
                        )}
                      </Text>
                      <Text style={{ fontSize: 12.5, color: colors.muted }}>
                        {preferredPipelineTool()
                          ? L(
                              `Starts with tool "${preferredPipelineTool()!.name}" followed by an AI answer step. You can switch tools anytime in the editor.`,
                              `将默认接入工具「${preferredPipelineTool()!.name}」并紧跟 AI 总结步骤，进入编排画布后可随时更换工具。`,
                            )
                          : L(
                              "Starts with a data gathering step followed by an AI answer step ready to bind any tool.",
                              "将生成「数据采集 → AI 总结」两步骨架，进入画布后可随时绑定任意工具。",
                            )}
                      </Text>
                    </View>
                  }
                >
                  <DataQaWizardSection
                    sqlConnections={sqlConnections()}
                    knowledgeConnections={knowledgeConnections()}
                    selectedSqlConnections={props.wizardSqlConnections}
                    selectedTablesByConn={props.wizardTablesByConn}
                    selectedKnowledgeConnections={props.wizardKnowledgeConnections}
                    onToggleSqlConnection={props.onToggleWizardSqlConnection}
                    onToggleSqlTable={props.onToggleWizardSqlTable}
                    onToggleKnowledgeConnection={props.onToggleWizardKnowledgeConnection}
                  />
                </If>
              </View>
            </SettingsGroup>
          </If>

          {/* 2B. Goal 4: Run a script on a schedule */}
          <If when={props.goal === "schedule"}>
            <SettingsGroup
              testID="wf-chooser-schedule-section"
              title={L("Schedule & script", "定时计划与脚本")}
              hint={L(
                "Creates a single-step scheduled workflow ready to test immediately.",
                "创建一个单步定时工作流，可立即测试运行并按计划自动执行。",
              )}
            >
              <View style={{ padding: 14, gap: 14 }}>
                <Field
                  label={L("Cadence", "执行频率")}
                  description={L(
                    "Interval (e.g. every 5m, every 1h) or 5-field Cron (e.g. 0 9 * * *).",
                    "支持固定间隔（如 every 5m、every 1h）或 5 段 Cron 表达式（如 0 9 * * *）。",
                  )}
                >
                  <View style={{ gap: 8 }}>
                    <ToggleChipGroup>
                      <Each of={[...CHOOSER_SCHEDULE_PRESETS]} key={(p) => p.testID}>
                        {(preset) => (
                          <ToggleChip
                            showCheck
                            tone="neutral"
                            size="sm"
                            testID={preset().testID}
                            pressed={props.scheduleExpression.trim() === preset().expr}
                            label={schedulePresetDisplay(preset().expr)}
                            onChange={() => props.onChangeScheduleExpression(preset().expr)}
                          />
                        )}
                      </Each>
                    </ToggleChipGroup>
                    <Input
                      testID="wf-chooser-schedule-expr"
                      value={props.scheduleExpression}
                      placeholder="every 5m"
                      onChange={props.onChangeScheduleExpression}
                    />
                  </View>
                </Field>

                <Field label={L("What to run", "执行内容")}>
                  <View style={{ gap: 10 }}>
                    <Segmented
                      fill
                      size="small"
                      value={props.scheduleTarget}
                      accessibilityLabel={L("Scheduled execution target", "定时执行类型")}
                      options={[
                        {
                          value: "bash",
                          label: L("Shell script", "Shell 脚本"),
                          testID: "wf-chooser-sched-bash",
                        },
                        {
                          value: "ts",
                          label: "TypeScript",
                          testID: "wf-chooser-sched-ts",
                        },
                        {
                          value: "tool",
                          label: L("Existing tool", "已有工具"),
                          testID: "wf-chooser-sched-tool",
                        },
                      ]}
                      onChange={props.onChangeScheduleTarget}
                    />

                    <If when={props.scheduleTarget === "bash"}>
                      <Textarea
                        testID="wf-chooser-sched-bash-cmd"
                        monospace
                        minHeight={84}
                        value={props.scheduleBashCmd}
                        placeholder='echo "Scheduled run completed"'
                        onChange={props.onChangeScheduleBashCmd}
                      />
                    </If>

                    <If when={props.scheduleTarget === "ts"}>
                      <Textarea
                        testID="wf-chooser-sched-ts-code"
                        monospace
                        minHeight={96}
                        value={props.scheduleTsCode}
                        placeholder="export default async function (input, ctx) { return { ok: true }; }"
                        onChange={props.onChangeScheduleTsCode}
                      />
                    </If>

                    <If when={props.scheduleTarget === "tool"}>
                      <If
                        when={toolSelectOptions().length > 0}
                        else={
                          <Text style={{ fontSize: 12.5, color: colors.muted }}>
                            {L(
                              "No tools available in this workspace yet. Switch to Shell or TypeScript above.",
                              "当前工作区暂无已有工具，可切换为上方的 Shell 或 TypeScript 脚本。",
                            )}
                          </Text>
                        }
                      >
                        <SelectField
                          testID="wf-chooser-sched-tool-select"
                          value={props.scheduleToolName}
                          items={toolSelectOptions()}
                          searchable={toolSelectOptions().length > 5}
                          placeholder={L("Select a tool…", "选择一个工具…")}
                          onChange={props.onChangeScheduleToolName}
                        />
                      </If>
                    </If>
                  </View>
                </Field>
              </View>
            </SettingsGroup>
          </If>

          {/* 2C. Goal 5: React to external events */}
          <If when={props.goal === "trigger"}>
            <SettingsGroup
              testID="wf-chooser-trigger-section"
              title={L("Event trigger preset", "选择事件触发方式")}
              hint={L(
                "You can customize trigger secrets, glob filters, and input mapping on the Start node.",
                "创建后可在画布的「开始」节点随时调整触发密钥、路径规则与入参映射。",
              )}
            >
              <View>
                <ActionSurface
                  testID="wf-chooser-trigger-webhook"
                  accessibilityLabel="Webhook"
                  selected={props.triggerPreset === "webhook"}
                  onPress={() => props.onChangeTriggerPreset("webhook")}
                  hoverStyle={
                    props.triggerPreset === "webhook"
                      ? undefined
                      : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                  }
                  activeStyle={
                    reduceMotion()
                      ? {
                          backgroundColor:
                            props.triggerPreset === "webhook"
                              ? tints.info
                              : alpha(colors.text, fill.ghostPress / 2),
                        }
                      : {
                          backgroundColor:
                            props.triggerPreset === "webhook"
                              ? tints.info
                              : alpha(colors.text, fill.ghostPress / 2),
                          transform: [{ scale: press.row }],
                        }
                  }
                  focusStyle={focusRing()}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 12,
                    paddingHorizontal: 16,
                    paddingVertical: 12,
                    backgroundColor:
                      props.triggerPreset === "webhook" ? tints.info : "transparent",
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
                    <Icon
                      name="globe"
                      size={16}
                      tint={props.triggerPreset === "webhook" ? colors.info : colors.muted}
                    />
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                        Webhook
                      </Text>
                      <Text style={{ fontSize: 12.5, color: colors.muted }}>
                        {L(
                          "Starts on an authenticated HTTP POST request to this workflow's webhook URL.",
                          "当外部系统向工作流专属地址发送带密钥的 HTTP POST 请求时自动运行。",
                        )}
                      </Text>
                    </View>
                    <If when={props.triggerPreset === "webhook"}>
                      <Icon name="check" size={16} tint={colors.info} />
                    </If>
                  </>
                </ActionSurface>

                <ActionSurface
                  testID="wf-chooser-trigger-file-watch"
                  accessibilityLabel={L("File watch", "文件监听")}
                  selected={props.triggerPreset === "file_watch"}
                  onPress={() => props.onChangeTriggerPreset("file_watch")}
                  hoverStyle={
                    props.triggerPreset === "file_watch"
                      ? undefined
                      : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                  }
                  activeStyle={
                    reduceMotion()
                      ? {
                          backgroundColor:
                            props.triggerPreset === "file_watch"
                              ? tints.info
                              : alpha(colors.text, fill.ghostPress / 2),
                        }
                      : {
                          backgroundColor:
                            props.triggerPreset === "file_watch"
                              ? tints.info
                              : alpha(colors.text, fill.ghostPress / 2),
                          transform: [{ scale: press.row }],
                        }
                  }
                  focusStyle={focusRing()}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 12,
                    paddingHorizontal: 16,
                    paddingVertical: 12,
                    borderTopWidth: 1,
                    borderTopColor: cardEdge(),
                    backgroundColor:
                      props.triggerPreset === "file_watch" ? tints.info : "transparent",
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
                    <Icon
                      name="folder"
                      size={16}
                      tint={props.triggerPreset === "file_watch" ? colors.info : colors.muted}
                    />
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                        {L("File watch", "文件监听")}
                      </Text>
                      <Text style={{ fontSize: 12.5, color: colors.muted }}>
                        {L(
                          "Starts automatically when files matching a path pattern are created or modified.",
                          "当工作区内匹配指定通配路径的文件新增或修改时自动运行。",
                        )}
                      </Text>
                    </View>
                    <If when={props.triggerPreset === "file_watch"}>
                      <Icon name="check" size={16} tint={colors.info} />
                    </If>
                  </>
                </ActionSurface>

                <If when={props.triggerPreset === "file_watch"}>
                  <View
                    style={{
                      paddingHorizontal: 16,
                      paddingVertical: 12,
                      borderTopWidth: 1,
                      borderTopColor: cardEdge(),
                    }}
                  >
                    <Field
                      label={L("Watched paths", "监听文件路径")}
                      description={L(
                        "Comma-separated glob patterns relative to the workspace root.",
                        "工作区相对路径通配符（多个可用逗号分隔）。",
                      )}
                    >
                      <Input
                        testID="wf-chooser-trigger-paths"
                        value={props.triggerPaths}
                        placeholder="inbox/*.md"
                        onChange={props.onChangeTriggerPaths}
                      />
                    </Field>
                  </View>
                </If>
              </View>
            </SettingsGroup>
          </If>

          {/* 2D. Goal 7: My templates */}
          <If when={props.goal === "templates"}>
            <SettingsGroup
              testID="wf-chooser-templates-section"
              title={L("Saved templates", "已保存的模板")}
              hint={L(
                "Pick one of your saved workflow templates to clone its steps and configuration.",
                "选择一个已保存的模板以复用其步骤编排与配置。",
              )}
            >
              <If
                when={getCustomTemplates().length > 0}
                else={
                  <Empty
                    icon="bookmark"
                    title={L("No saved templates yet", "暂无自定义模板")}
                    description={L(
                      "Open any workflow and click Save as template to reuse its structure here.",
                      "在工作流列表或编辑器中点击「存为模板」，即可在此快速复用。",
                    )}
                  />
                }
              >
                <View>
                  <Each of={getCustomTemplates()} key={(t: CustomWorkflowTemplate) => t.id}>
                    {(tpl, idx) => {
                      const selected = () => props.selectedCustomTemplateId === tpl().id;
                      return (
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            paddingHorizontal: 12,
                            paddingVertical: 10,
                            borderTopWidth: idx() === 0 ? 0 : 1,
                            borderTopColor: cardEdge(),
                            backgroundColor: selected() ? tints.info : "transparent",
                          }}
                        >
                          <ActionSurface
                            testID={`wf-custom-tpl-${tpl().id}`}
                            accessibilityLabel={tpl().name}
                            selected={selected()}
                            onPress={() =>
                              props.onChangeSelectedCustomTemplateId(tpl().id)
                            }
                            hoverStyle={
                              selected()
                                ? undefined
                                : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                            }
                            activeStyle={
                              reduceMotion()
                                ? {
                                    backgroundColor: selected()
                                      ? tints.info
                                      : alpha(colors.text, fill.ghostPress / 2),
                                  }
                                : {
                                    backgroundColor: selected()
                                      ? tints.info
                                      : alpha(colors.text, fill.ghostPress / 2),
                                    transform: [{ scale: press.row }],
                                  }
                            }
                            focusStyle={focusRing()}
                            style={{
                              flex: 1,
                              minWidth: 0,
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 10,
                              paddingVertical: 2,
                              paddingHorizontal: 4,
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
                              <Icon
                                name={selected() ? "check" : "bookmark"}
                                size={15}
                                tint={selected() ? colors.info : colors.muted}
                              />
                              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                                <Text
                                  style={{
                                    fontSize: 13.5,
                                    fontWeight: selected() ? "600" : "500",
                                    color: colors.text,
                                    numberOfLines: 1,
                                  }}
                                >
                                  {tpl().name}
                                </Text>
                                <If when={Boolean(tpl().description)}>
                                  <Text
                                    style={{
                                      fontSize: 12,
                                      color: colors.muted,
                                      numberOfLines: 1,
                                    }}
                                  >
                                    {tpl().description}
                                  </Text>
                                </If>
                              </View>
                            </>
                          </ActionSurface>
                          <IconButton
                            icon="trash"
                            size="sm"
                            testID={`wf-custom-tpl-delete-${tpl().id}`}
                            label={L("Delete template", "删除模板")}
                            onPress={() => {
                              if (selected()) props.onChangeSelectedCustomTemplateId(null);
                              removeCustomTemplate(tpl().id);
                            }}
                          />
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </If>
            </SettingsGroup>
          </If>

          {/* 3. Title Input (+ Conditional No-Default-Model Inline Prompt) */}
          <SettingsGroup title={L("Title & create", "命名与创建")}>
            <View>
              <SettingsItem first>
                <Field
                  label={L("Title", "名称")}
                  required
                  description={L(
                    "Any readable title in Chinese or English. An ASCII identifier is generated automatically and can be edited later in Advanced settings.",
                    "支持中文或英文名称；系统会自动生成对应的工作流标识，创建后可在高级设置中修改。",
                  )}
                >
                  <Input
                    testID="wf-chooser-title-input"
                    value={props.title}
                    placeholder={L("e.g. Refund Q&A or 售后退款答疑", "例如：售后退款答疑")}
                    onChange={props.onChangeTitle}
                    onSubmit={() => {
                      if (canCreate()) props.onCreate();
                    }}
                  />
                </Field>
                <If when={Boolean(props.title.trim())}>
                  <View
                    testID="wf-chooser-slug-preview"
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 6,
                      flexWrap: "wrap",
                    }}
                  >
                    <Text style={{ fontSize: 12, color: colors.faint }}>
                      {L("Generated file:", "生成文件：")}
                    </Text>
                    <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                      {`workflows/${derivedSlug()}.md`}
                    </Text>
                  </View>
                </If>
              </SettingsItem>

              <If when={!hasWorkspaceDefaultModel()}>
                <SettingsItem>
                  <View
                    testID="wf-chooser-model-prompt"
                    style={{
                      padding: 12,
                      borderRadius: corner.field,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: alpha(colors.warn, 0.35),
                      backgroundColor: tints.warn,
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
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flex: 1 }}>
                        <Icon name="alert" size={14} tint={colors.warn} />
                        <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                          {L(
                            "No workspace default model configured",
                            "当前工作区未设置默认对话模型",
                          )}
                        </Text>
                      </View>
                      <Button
                        size="sm"
                        variant="outline"
                        icon="settings"
                        testID="wf-chooser-model-settings-btn"
                        label={L("Model settings…", "前往模型设置…")}
                        onPress={props.onOpenModelSettings}
                      />
                    </View>

                    <If
                      when={chatModelOptions().length > 0}
                      else={
                        <Text style={{ fontSize: 12.5, color: colors.muted }}>
                          {L(
                            "Add a chat model in Settings › Models to run AI steps.",
                            "请在「设置 › 模型」中添加对话模型并设为默认，以便运行 AI 步骤。",
                          )}
                        </Text>
                      }
                    >
                      <Field
                        label={L("Pick a model for this workflow", "为当前工作流选择一个模型")}
                        description={L(
                          "Or set a workspace default in Settings › Models so new workflows inherit it automatically.",
                          "也可前往「设置 › 模型」设为工作区默认模型，之后新建工作流将自动继承。",
                        )}
                      >
                        <SelectField
                          testID="wf-chooser-model-select"
                          value={props.selectedModel || null}
                          items={chatModelOptions()}
                          placeholder={L("Select chat model", "选择对话模型")}
                          onChange={(val) => {
                            if (val) props.onChangeSelectedModel(val);
                          }}
                        />
                      </Field>
                    </If>
                  </View>
                </SettingsItem>
              </If>
            </View>
          </SettingsGroup>

          {/* Actions */}
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "flex-end",
              gap: 10,
            }}
          >
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              testID="wf-chooser-cancel-btn"
              onPress={props.onCancel}
            />
            <Button
              variant="primary"
              icon="play"
              label={L("Create workflow", "创建工作流")}
              loading={props.creating}
              disabled={!canCreate()}
              testID="wf-chooser-create-btn"
              onPress={props.onCreate}
            />
          </View>
        </Column>
      </Scroll>
    </View>
  );
}
