import { Scroll, signal, Text, View } from "nsh";
import { RunExecutionView } from "../../components/RunExecutionView";
import {
  buildPayloadFromSchemaValues,
  SchemaInputForm,
} from "../../components/SchemaInputForm";
import { TokenBudgetMeter } from "../../components/TokenBudgetView";
import { StepDebugInspector } from "../../components/workflow-builder/inspector/StepDebugInspector";
import { L } from "../../lib/i18n";
import { isTerminalRunStatus } from "../../lib/statusFormat";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { RunDetail, StepDefinition } from "../../store/types";
import {
  alpha,
  Button,
  colors,
  corner,
  Empty,
  pushToast,
  Segmented,
  Separator,
  Textarea,
  tints,
} from "../../ui";
import { WorkflowChatPanel } from "./WorkflowChatPanel";

export interface WorkflowRunAndTestsPaneProps {
  debugSubMode: "single" | "chat";
  onChangeDebugSubMode: (mode: "single" | "chat") => void;
  inputMode: "form" | "json";
  onChangeInputMode: (mode: "form" | "json") => void;
  formFields: Record<string, string>;
  onChangeFormFields: (next: Record<string, string>) => void;
  rawJson: string;
  onChangeRawJson: (val: string) => void;
  running: boolean;
  errorCount: number;
  liveDetail: RunDetail | null;
  /** Non-null when user clicked a step in the left flow canvas while in Debug mode. */
  inspectedStep?: { step: StepDefinition; stepIndex: number } | null;
  onClearInspectedStep?: () => void;
  onBackToConfigure?: () => void;
  onOpenWorkflowConfigure?: () => void;
  onRun: () => void;
  onOpenSavePreset: () => void;
  onSavedTest?: (caseName: string) => void;
  onSavedEval?: (caseId: string) => void;
}

export function WorkflowRunAndTestsPane(props: WorkflowRunAndTestsPaneProps) {
  const store = useWorkbenchStore();
  const cancelling = signal(false);
  const savingTest = signal(false);
  const savingEval = signal(false);

  const hasConversation = () => Boolean(store.workflows.selectedWorkflow()?.parsed?.conversation);

  const currentWfCanonicalName = () =>
    store.workflows.selectedWorkflow()?.parsed?.name || store.workflows.selectedWorkflowName() || "";

  const runBlockedReason = (): string | undefined => {
    if (props.errorCount > 0) {
      return L(
        `Cannot run: fix ${props.errorCount} validation error(s) first.`,
        `无法运行：请先修复 ${props.errorCount} 个校验错误。`,
      );
    }
    if (!store.workflows.selectedWorkflowName()) {
      return L("Select or save a workflow first.", "请先选择或保存工作流。");
    }
    return undefined;
  };

  const handleCancelLiveRun = async () => {
    const traceId = props.liveDetail?.run.trace_id;
    if (!traceId || cancelling()) return;
    cancelling.set(true);
    try {
      await store.runs.cancelRun(traceId);
    } catch (err) {
      pushToast({
        title: L("Failed to cancel run", "中止运行失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      cancelling.set(false);
    }
  };

  const handleSaveAsTest = async () => {
    const traceId = props.liveDetail?.run.trace_id;
    if (!traceId || savingTest()) return;
    savingTest.set(true);
    try {
      const saved = await store.quality.saveRunAsTestCase(traceId);
      void store.quality.refreshWorkspaceTests(store.workspaces.activeWorkspaceId());
      pushToast({
        title: L("Saved as test case", "已保存为测试用例"),
        description: saved.case_name,
        tone: "success",
      });
      props.onSavedTest?.(saved.case_name);
    } catch (err) {
      pushToast({
        title: L("Failed to save test case", "保存测试用例失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingTest.set(false);
    }
  };

  const handleAddToEval = async () => {
    const detail = props.liveDetail;
    const wf = currentWfCanonicalName();
    if (!detail || !wf || savingEval()) return;
    savingEval.set(true);
    try {
      const saved = await store.quality.saveRunAsEvalCase(wf, detail.run.trace_id);
      pushToast({
        title: L("Added to eval suite", "已加入评测集"),
        description: saved.case_id,
        tone: "success",
      });
      props.onSavedEval?.(saved.case_id);
    } catch (err) {
      pushToast({
        title: L("Failed to add to eval suite", "加入评测集失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      savingEval.set(false);
    }
  };

  const canSaveLiveRun = () => {
    const det = props.liveDetail;
    if (!det) return false;
    return isTerminalRunStatus(det.run.status) && !det.run.workflow_name.startsWith("job:");
  };

  const liveRunToShow = () => (canSaveLiveRun() ? props.liveDetail : null);

  return (
    <DebugPaneBody
      props={props}
      selectedWorkflowName={store.workflows.selectedWorkflowName()}
      workflowDetail={store.workflows.selectedWorkflow()}
      hasConversation={hasConversation}
      currentWfCanonicalName={currentWfCanonicalName}
      runBlockedReason={runBlockedReason}
      cancelling={cancelling}
      savingTest={savingTest}
      savingEval={savingEval}
      canSaveLiveRun={liveRunToShow}
      onCancel={() => void handleCancelLiveRun()}
      onOpenRunDetail={(tid) => void store.shell.openRunDetail(tid)}
      onSaveAsTest={() => void handleSaveAsTest()}
      onAddToEval={() => void handleAddToEval()}
    />
  );
}

function DebugPaneBody(p: {
  props: WorkflowRunAndTestsPaneProps;
  selectedWorkflowName: string | null;
  workflowDetail: ReturnType<ReturnType<typeof useWorkbenchStore>["workflows"]["selectedWorkflow"]>;
  hasConversation: () => boolean;
  currentWfCanonicalName: () => string;
  runBlockedReason: () => string | undefined;
  cancelling: () => boolean;
  savingTest: () => boolean;
  savingEval: () => boolean;
  canSaveLiveRun: () => RunDetail | null;
  onCancel: () => void;
  onOpenRunDetail: (traceId: string) => void;
  onSaveAsTest: () => void;
  onAddToEval: () => void;
}) {
  return (
    <View testID="wf-test-runner-pane" style={{ flex: 1 }}>
      <If
        when={p.props.inspectedStep}
        else={
          <View style={{ flex: 1 }}>
            {/* Debug sub-modes: Single | Chat */}
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingHorizontal: 14,
                paddingVertical: 10,
                borderBottomWidth: 1,
                borderBottomColor: colors.line,
              }}
            >
              <View style={{ flex: 1 }}>
                <Segmented
                  fill
                  size="small"
                  value={p.props.debugSubMode}
                  accessibilityLabel={L("Debug mode", "调试子模式")}
                  options={[
                    {
                      value: "single",
                      label: L("Single", "单次"),
                      testID: "wf-debug-mode-single",
                    },
                    {
                      value: "chat",
                      label: L("Chat", "对话"),
                      testID: "wf-debug-mode-chat",
                    },
                  ]}
                  onChange={p.props.onChangeDebugSubMode}
                />
              </View>
            </View>

            <If when={p.props.debugSubMode === "chat"}>
              <If
                when={p.hasConversation()}
                else={
                  <View style={{ flex: 1, justifyContent: "center", padding: 20 }}>
                    <Empty
                      icon="bot"
                      title={L("Multi-turn conversation disabled", "尚未开启多轮对话")}
                      description={L(
                        "Enable multi-turn conversation under Workflow Configure → Advanced to debug in Chat mode.",
                        "请在右侧「配置 → 工作流设置 → 高级」中开启多轮对话后使用对话调试。",
                      )}
                      action={
                        <If when={Boolean(p.props.onOpenWorkflowConfigure)}>
                          <Button
                            size="sm"
                            variant="outline"
                            label={L("Configure conversation", "前往配置多轮对话")}
                            testID="wf-debug-enable-conversation-btn"
                            onPress={() => p.props.onOpenWorkflowConfigure?.()}
                          />
                        </If>
                      }
                    />
                  </View>
                }
              >
                <WorkflowChatPanel
                  workflowName={p.selectedWorkflowName}
                  detail={p.workflowDetail}
                />
              </If>
            </If>

            <If when={p.props.debugSubMode === "single"}>
              <Scroll style={{ flex: 1 }}>
                <View style={{ padding: 14, gap: 14 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
                      {L("Test input", "调试输入")}
                    </Text>
                    <Segmented
                      size="small"
                      value={p.props.inputMode}
                      options={[
                        { value: "form", label: L("Form", "表单") },
                        { value: "json", label: "JSON" },
                      ]}
                      onChange={(v) => {
                        if (v === "json") {
                          const payload = buildPayloadFromSchemaValues(
                            p.workflowDetail?.inputs ?? [],
                            p.props.formFields,
                          );
                          p.props.onChangeRawJson(JSON.stringify(payload, null, 2));
                        }
                        p.props.onChangeInputMode(v);
                      }}
                    />
                  </View>

                  <TokenBudgetMeter
                    status={p.workflowDetail?.token_budget_status}
                    compact
                    testID="wf-runner-budget-strip"
                  />

                  <If
                    when={p.props.inputMode === "form"}
                    else={
                      <Textarea
                        value={p.props.rawJson}
                        monospace
                        minHeight={130}
                        onChange={p.props.onChangeRawJson}
                      />
                    }
                  >
                    <SchemaInputForm
                      fields={p.workflowDetail?.inputs ?? []}
                      values={p.props.formFields}
                      onChange={p.props.onChangeFormFields}
                      defaultsToggleTestID="wf-runner-defaults-toggle"
                      resetKey={p.workflowDetail?.name ?? null}
                      compact
                      emptyText={L(
                        "No input fields inferred; switch to JSON if passing custom arguments.",
                        "未扫描到输入变量；如需传入自定义参数请切换到 JSON。",
                      )}
                    />
                  </If>

                  <If when={p.props.errorCount > 0}>
                    <View
                      testID="wf-debug-run-blocked-notice"
                      style={{
                        paddingHorizontal: 10,
                        paddingVertical: 7,
                        borderRadius: corner.field,
                        backgroundColor: tints.warn,
                        borderWidth: 1,
                        borderColor: alpha(colors.warn, 0.3),
                      }}
                    >
                      <Text style={{ fontSize: 12, color: colors.warn }}>
                        {p.runBlockedReason()}
                      </Text>
                    </View>
                  </If>

                  <View style={{ gap: 8 }}>
                    <View style={{ flexDirection: "row", gap: 8 }}>
                      <If
                        when={p.runBlockedReason()}
                        else={
                          <Button
                            variant="primary"
                            icon="play"
                            label={L("Run workflow", "运行工作流")}
                            kbd="⌘↵"
                            grow
                            loading={p.props.running}
                            disabled={false}
                            accessibilityLabel={L("Run workflow", "运行工作流")}
                            testID="studio-run-workflow-btn"
                            onPress={p.props.onRun}
                          />
                        }
                      >
                        {(reason) => (
                          <Button
                            variant="primary"
                            icon="play"
                            label={L("Run workflow", "运行工作流")}
                            kbd="⌘↵"
                            grow
                            loading={p.props.running}
                            disabled
                            tooltip={reason()}
                            accessibilityLabel={reason()}
                            testID="studio-run-workflow-btn"
                            onPress={p.props.onRun}
                          />
                        )}
                      </If>
                    </View>
                    <View style={{ flexDirection: "row" }}>
                      <Button
                        size="sm"
                        variant="outline"
                        icon="pin"
                        grow
                        label={L("Save as Quick-Run Preset", "存为快捷运行预设")}
                        testID="wf-save-preset-btn"
                        disabled={!p.selectedWorkflowName}
                        onPress={p.props.onOpenSavePreset}
                      />
                    </View>
                  </View>

                  <If when={p.props.liveDetail}>
                    {(detail) => (
                      <>
                        <Separator />
                        <RunExecutionView
                          traceId={detail().run.trace_id}
                          compact
                          showHeader
                          onCancel={p.onCancel}
                          cancelling={p.cancelling()}
                          cancelTestID="wf-live-cancel-btn"
                          onOpenDetail={() => p.onOpenRunDetail(detail().run.trace_id)}
                          openDetailTestID="wf-live-open-detail-btn"
                          outputSectionTestID="wf-live-output-section"
                        />
                        <If when={Boolean(p.canSaveLiveRun())}>
                          <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
                            <Button
                              size="sm"
                              variant="outline"
                              icon="check"
                              grow
                              loading={p.savingTest()}
                              label={L("Save as Test", "存为测试")}
                              testID="wf-debug-save-test-btn"
                              onPress={p.onSaveAsTest}
                            />
                            <Button
                              size="sm"
                              variant="outline"
                              icon="layers"
                              grow
                              loading={p.savingEval()}
                              label={L("Add to Eval Suite", "加入评测集")}
                              testID="wf-debug-add-eval-btn"
                              onPress={p.onAddToEval}
                            />
                          </View>
                        </If>
                      </>
                    )}
                  </If>
                </View>
              </Scroll>
            </If>
          </View>
        }
      >
        {(inspected) => (
          <View style={{ flex: 1 }}>
            <If when={Boolean(p.props.onClearInspectedStep)}>
              <View
                style={{
                  paddingHorizontal: 14,
                  paddingTop: 8,
                  paddingBottom: 2,
                  backgroundColor: colors.surface,
                }}
              >
                <Button
                  size="sm"
                  variant="ghost"
                  icon="back"
                  label={L("All run summary", "返回运行总览")}
                  testID="wf-debug-show-run-summary"
                  onPress={() => p.props.onClearInspectedStep?.()}
                />
              </View>
            </If>
            <StepDebugInspector
              step={inspected().step}
              stepIndex={inspected().stepIndex}
              liveRunDetail={p.props.liveDetail}
              onBackToConfigure={() => p.props.onBackToConfigure?.()}
            />
          </View>
        )}
      </If>
    </View>
  );
}
