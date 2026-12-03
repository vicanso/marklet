import { effect, Scroll, signal, Text, View } from "nsh";
import { WorkflowChatPanel } from "./WorkflowChatPanel";
import { WorkflowEvalsPanel } from "./WorkflowEvalsPanel";
import { RunExecutionView } from "../../components/RunExecutionView";
import {
  buildPayloadFromSchemaValues,
  SchemaInputForm,
} from "../../components/SchemaInputForm";
import { TokenBudgetMeter } from "../../components/TokenBudgetView";
import { L } from "../../lib/i18n";
import {
  cancelRun,
  getActiveWorkspaceId,
  getLastTestRunSummary,
  getSelectedWorkflowName,
  getStreamingText,
  getTestResultsByKey,
  getWorkflowDetail,
  getWorkflowPaneTab,
  getWorkspaceEvalSuites,
  getWorkspaceTestDiagnostics,
  getWorkspaceTestSuites,
  isTestsRunning,
  openRunDetail,
  refreshEvalResults,
  refreshWorkspaceEvals,
  refreshWorkspaceTests,
  setWorkflowPaneTab,
} from "../../store/appStore";
import type {
  EvalSuiteSummary,
  RunDetail,
  TestCaseResult,
  WorkflowTestCaseSummary,
  WorkflowTestSuiteSummary,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  Empty,
  Field,
  fill,
  Icon,
  Input,
  mono,
  pushToast,
  Segmented,
  Separator,
  SplitPane,
  Textarea,
  tints,
} from "../../ui";

export interface WorkflowRunAndTestsPaneProps {
  inputMode: "form" | "json";
  onChangeInputMode: (mode: "form" | "json") => void;
  formFields: Record<string, string>;
  onChangeFormFields: (next: Record<string, string>) => void;
  rawJson: string;
  onChangeRawJson: (val: string) => void;
  sessionId: string;
  onChangeSessionId: (val: string) => void;
  advancedOpen: boolean;
  onToggleAdvanced: () => void;
  running: boolean;
  errorCount: number;
  liveDetail: RunDetail | null;
  onRun: () => void;
  onOpenSavePreset: () => void;
  onRunTests: (wfName: string, wsId: string) => void;
}

export function WorkflowRunAndTestsPane(props: WorkflowRunAndTestsPaneProps) {
  const cancelling = signal(false);
  const expandedFailedKeys = signal<Record<string, boolean>>({});
  const hasConversation = () => Boolean(getWorkflowDetail()?.parsed?.conversation);

  effect(() => {
    const det = getWorkflowDetail();
    if (det !== null && !det.parsed?.conversation && getWorkflowPaneTab() === "chat") {
      setWorkflowPaneTab("run");
    }
  });

  const currentWfCanonicalName = () =>
    getWorkflowDetail()?.parsed?.name || getSelectedWorkflowName() || "";

  const currentTestSuite = (): WorkflowTestSuiteSummary | null => {
    const selected = getSelectedWorkflowName();
    const canonical = currentWfCanonicalName();
    const fileStem = getWorkflowDetail()?.file_name?.replace(/\.md$/, "");
    return (
      getWorkspaceTestSuites().find(
        (s) =>
          (canonical && s.workflow === canonical) ||
          (selected && s.workflow === selected) ||
          (fileStem && s.file_name === `${fileStem}.test.yaml`),
      ) ?? null
    );
  };

  const directTestCases = (): WorkflowTestCaseSummary[] => currentTestSuite()?.cases ?? [];

  const currentEvalSuite = (): EvalSuiteSummary | null => {
    const selected = getSelectedWorkflowName();
    const canonical = currentWfCanonicalName();
    const fileStem = getWorkflowDetail()?.file_name?.replace(/\.md$/, "");
    return (
      getWorkspaceEvalSuites().find(
        (s) =>
          (canonical && s.workflow === canonical) ||
          (selected && s.workflow === selected) ||
          (fileStem && s.file_name === `${fileStem}.eval.yaml`),
      ) ?? null
    );
  };

  const currentEvalCasesCount = () => currentEvalSuite()?.cases.length ?? 0;

  const lookupCaseResult = (wfName: string, caseName: string): TestCaseResult | undefined =>
    getTestResultsByKey()[`${wfName}::${caseName}`];

  const callerTestResults = (): TestCaseResult[] => {
    const summary = getLastTestRunSummary();
    const canonical = currentWfCanonicalName();
    const selected = getSelectedWorkflowName();
    if (!summary || (!canonical && !selected)) return [];
    return summary.results.filter(
      (r) => r.workflow !== canonical && r.workflow !== selected,
    );
  };

  const toggleFailureExpanded = (key: string) => {
    expandedFailedKeys.update((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const handleCancelLiveRun = async () => {
    const traceId = props.liveDetail?.run.trace_id;
    if (!traceId || cancelling()) return;
    cancelling.set(true);
    try {
      await cancelRun(traceId);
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

  return (
    <SplitPane
      size={380}
      minSize={300}
      maxSize={520}
      style={{ backgroundColor: colors.background }}
    >
      <View testID="wf-test-runner-pane" style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 20, paddingBottom: 12 }}>
          <Segmented
            fill
            size="small"
            value={getWorkflowPaneTab()}
            accessibilityLabel={L("Workflow right panel mode", "工作流侧栏模式")}
            options={[
              {
                value: "run",
                label: L("Run", "调试运行"),
                testID: "wf-pane-tab-run",
              },
              ...(hasConversation()
                ? [
                    {
                      value: "chat" as const,
                      label: L("Chat", "对话"),
                      testID: "wf-pane-tab-chat",
                    },
                  ]
                : []),
              {
                value: "tests",
                label: L("Tests", "测试"),
                count: directTestCases().length > 0 ? directTestCases().length : undefined,
                testID: "wf-pane-tab-tests",
              },
              {
                value: "evals",
                label: L("Evals", "评测"),
                count: currentEvalCasesCount() > 0 ? currentEvalCasesCount() : undefined,
                testID: "wf-pane-tab-evals",
              },
            ]}
            onChange={(v) => {
              setWorkflowPaneTab(v);
              if (v === "tests") {
                void refreshWorkspaceTests(getActiveWorkspaceId());
              } else if (v === "evals") {
                const wsId = getActiveWorkspaceId();
                const wfName = currentWfCanonicalName();
                void refreshWorkspaceEvals(wsId);
                if (wfName) void refreshEvalResults(wfName, 20, wsId);
              }
            }}
          />
        </View>

        <If when={getWorkflowPaneTab() === "chat"}>
          <WorkflowChatPanel
            workflowName={getSelectedWorkflowName()}
            detail={getWorkflowDetail()}
          />
        </If>

        <If when={getWorkflowPaneTab() !== "chat"}>
          <Scroll style={{ flex: 1 }}>
            <View style={{ paddingHorizontal: 20, paddingBottom: 20, paddingTop: 4, gap: 16 }}>

          <If when={getWorkflowPaneTab() === "run"}>
            <>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
                  {L("Test run", "调试运行")}
                </Text>
                <Segmented
                  size="small"
                  value={props.inputMode}
                  options={[
                    { value: "form", label: L("Form", "表单") },
                    { value: "json", label: "JSON" },
                  ]}
                  onChange={(v) => {
                    if (v === "json") {
                      const payload = buildPayloadFromSchemaValues(
                        getWorkflowDetail()?.inputs ?? [],
                        props.formFields,
                      );
                      props.onChangeRawJson(JSON.stringify(payload, null, 2));
                    }
                    props.onChangeInputMode(v);
                  }}
                />
              </View>

              {/* Live Token Budget Telemetry & Tripped-Breaker Strip */}
              <TokenBudgetMeter
                status={getWorkflowDetail()?.token_budget_status}
                compact
                testID="wf-runner-budget-strip"
              />

              <If
                when={props.inputMode === "form"}
                else={
                  <Textarea
                    value={props.rawJson}
                    monospace
                    minHeight={130}
                    onChange={props.onChangeRawJson}
                  />
                }
              >
                <SchemaInputForm
                  fields={getWorkflowDetail()?.inputs ?? []}
                  values={props.formFields}
                  onChange={props.onChangeFormFields}
                  defaultsToggleTestID="wf-runner-defaults-toggle"
                  resetKey={getWorkflowDetail()?.name ?? null}
                  compact
                  emptyText={L(
                    "No input fields inferred; switch to JSON if passing custom arguments.",
                    "未扫描到输入变量；如需传入自定义参数请切换到 JSON。",
                  )}
                />
              </If>

              {/* Collapsible Advanced Options (Session ID) */}
              <Collapsible
                open={props.advancedOpen}
                style={{ gap: 8 }}
                content={
                  <Field label={L("Session ID (optional)", "会话 ID（可选）")}>
                    <Input
                      testID="wf-runner-session-id-input"
                      value={props.sessionId}
                      placeholder={L("Auto-generated if empty", "留空将自动生成")}
                      onChange={props.onChangeSessionId}
                    />
                  </Field>
                }
              >
                <DisclosureButton
                  testID="wf-runner-advanced-toggle"
                  expanded={props.advancedOpen}
                  accessibilityLabel={L("Advanced options", "高级选项")}
                  onPress={props.onToggleAdvanced}
                  hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 6,
                    paddingVertical: 4,
                    paddingHorizontal: 4,
                    borderRadius: corner.icon,
                  }}
                >
                  <Icon
                    name={props.advancedOpen ? "chevron-down" : "chevron"}
                    size={13}
                    tint={colors.faint}
                  />
                  <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
                    {L("Advanced options", "高级选项")}
                  </Text>
                  <If when={Boolean(props.sessionId.trim())}>
                    <Badge size="sm" variant="info" label={L("Session set", "已指定会话")} />
                  </If>
                </DisclosureButton>
              </Collapsible>

              <View style={{ gap: 8 }}>
                <View style={{ flexDirection: "row", gap: 8 }}>
                  <Button
                    variant="primary"
                    icon="play"
                    label={L("Run workflow", "运行工作流")}
                    kbd="⌘↵"
                    grow
                    loading={props.running}
                    disabled={props.errorCount > 0 || !getSelectedWorkflowName()}
                    testID="studio-run-workflow-btn"
                    onPress={props.onRun}
                  />
                </View>
                <View style={{ flexDirection: "row" }}>
                  <Button
                    size="sm"
                    variant="outline"
                    icon="pin"
                    grow
                    label={L("Save as Quick-Run Preset", "存为快捷运行预设")}
                    testID="wf-save-preset-btn"
                    disabled={!getSelectedWorkflowName()}
                    onPress={props.onOpenSavePreset}
                  />
                </View>
              </View>

              <If when={Boolean(props.liveDetail)}>
                <Separator />
                <RunExecutionView
                  detail={props.liveDetail!}
                  streamingText={getStreamingText(props.liveDetail!.run.trace_id)}
                  compact
                  showHeader
                  onCancel={() => void handleCancelLiveRun()}
                  cancelling={cancelling()}
                  cancelTestID="wf-live-cancel-btn"
                  onOpenDetail={() => void openRunDetail(props.liveDetail!.run.trace_id)}
                  openDetailTestID="wf-live-open-detail-btn"
                  outputSectionTestID="wf-live-output-section"
                />
              </If>
            </>
          </If>

          <If when={getWorkflowPaneTab() === "tests"}>
            <View testID="wf-tests-panel" style={{ gap: 12 }}>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <View style={{ gap: 2 }}>
                  <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
                    {L("Sealed tests", "密封测试")}
                  </Text>
                  <Text style={{ fontSize: 12, color: colors.muted }}>
                    {currentTestSuite()?.file_name ??
                      `${currentWfCanonicalName() || "workflow"}.test.yaml`}
                  </Text>
                </View>
                <Button
                  size="sm"
                  variant="primary"
                  icon="play"
                  label={L("Run tests", "运行测试")}
                  loading={isTestsRunning()}
                  disabled={!getSelectedWorkflowName()}
                  testID="wf-run-tests-btn"
                  onPress={() => {
                    const target = currentWfCanonicalName();
                    if (target) props.onRunTests(target, getActiveWorkspaceId());
                  }}
                />
              </View>

              <If
                when={getWorkspaceTestDiagnostics().some(
                  (d) =>
                    d.severity === "error" &&
                    currentTestSuite()?.file_name === d.file_name,
                )}
              >
                <View
                  testID="wf-tests-diagnostics"
                  style={{
                    padding: 10,
                    gap: 4,
                    borderRadius: corner.item,
                    backgroundColor: tints.danger,
                    borderWidth: 1,
                    borderColor: alpha(colors.danger, 0.3),
                  }}
                >
                  <Each
                    of={getWorkspaceTestDiagnostics().filter(
                      (d) =>
                        d.severity === "error" &&
                        currentTestSuite()?.file_name === d.file_name,
                    )}
                    key={(d, i) => `${d.code}:${i}`}
                  >
                    {(d) => (
                      <Text style={{ fontSize: 12, color: colors.danger }}>
                        {`[${d().code}] ${d().message}`}
                      </Text>
                    )}
                  </Each>
                </View>
              </If>

              <If
                when={directTestCases().length > 0}
                else={
                  <Empty
                    icon="check"
                    title={L("No test cases yet", "暂无测试用例")}
                    description={L(
                      'Open any finished run and click "Save as test case" to generate a regression test.',
                      "可在任意已完成的运行详情中点击「保存为测试用例」自动生成回放测试。",
                    )}
                  />
                }
              >
                <View style={{ gap: 6 }}>
                  <Each of={directTestCases()} key={(c) => c.name}>
                    {(c) => {
                      const suiteWf = currentTestSuite()?.workflow || currentWfCanonicalName();
                      const res = () =>
                        lookupCaseResult(suiteWf, c().name) ??
                        lookupCaseResult(currentWfCanonicalName(), c().name);
                      const rowKey = () => `${suiteWf}::${c().name}`;
                      const expanded = () => Boolean(expandedFailedKeys()[rowKey()]);
                      return (
                        <View
                          testID={`wf-test-case-${c().name}`}
                          style={{
                            borderRadius: corner.item,
                            borderWidth: 1,
                            borderColor: colors.border,
                            backgroundColor: colors.surface,
                            overflow: "hidden",
                          }}
                        >
                          <DisclosureButton
                            testID={`wf-test-case-btn-${c().name}`}
                            expanded={expanded()}
                            accessibilityLabel={c().name}
                            onPress={() => toggleFailureExpanded(rowKey())}
                            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 8,
                              paddingHorizontal: 10,
                              paddingVertical: 8,
                            }}
                          >
                            <View style={{ flex: 1, gap: 2 }}>
                              <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.text }}>
                                {c().name}
                              </Text>
                              <If when={Boolean(res())}>
                                <Text style={{ fontSize: 11.5, color: colors.faint }}>
                                  {`${res()!.duration_ms}ms`}
                                </Text>
                              </If>
                            </View>
                            <Badge
                              size="sm"
                              variant={
                                res() ? (res()!.passed ? "info" : "danger") : "neutral"
                              }
                              label={
                                res()
                                  ? res()!.passed
                                    ? L("Passed", "通过")
                                    : L("Failed", "失败")
                                  : L("Not run", "未运行")
                              }
                            />
                          </DisclosureButton>
                          <If when={Boolean(res() && !res()!.passed && expanded())}>
                            <View
                              testID={`wf-test-case-failures-${c().name}`}
                              style={{
                                paddingHorizontal: 10,
                                paddingVertical: 8,
                                gap: 4,
                                borderTopWidth: 1,
                                borderColor: colors.border,
                                backgroundColor: tints.danger,
                              }}
                            >
                              <Each of={res()?.failures ?? []} key={(_f, idx) => String(idx)}>
                                {(msg) => (
                                  <Text
                                    style={{ fontSize: 11.5, color: colors.danger, fontFamily: mono }}
                                  >
                                    {msg()}
                                  </Text>
                                )}
                              </Each>
                            </View>
                          </If>
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </If>

              <If when={callerTestResults().length > 0}>
                <Separator />
                <View testID="wf-caller-tests-section" style={{ gap: 8 }}>
                  <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.muted }}>
                    {L("Caller regression tests", "调用方回归测试")}
                  </Text>
                  <Each of={callerTestResults()} key={(r) => `${r.workflow}::${r.case}`}>
                    {(r) => {
                      const rowKey = () => `caller::${r().workflow}::${r().case}`;
                      const expanded = () => Boolean(expandedFailedKeys()[rowKey()]);
                      return (
                        <View
                          testID={`wf-caller-test-${r().workflow}`}
                          style={{
                            borderRadius: corner.item,
                            borderWidth: 1,
                            borderColor: colors.border,
                            backgroundColor: colors.surface,
                            overflow: "hidden",
                          }}
                        >
                          <DisclosureButton
                            testID={`wf-caller-test-btn-${r().workflow}-${r().case}`}
                            expanded={expanded()}
                            accessibilityLabel={`${r().workflow} ${r().case}`}
                            onPress={() => toggleFailureExpanded(rowKey())}
                            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 8,
                              paddingHorizontal: 10,
                              paddingVertical: 8,
                            }}
                          >
                            <View style={{ flex: 1, gap: 2 }}>
                              <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.text }}>
                                {`${r().workflow} :: ${r().case}`}
                              </Text>
                              <Text style={{ fontSize: 11.5, color: colors.faint }}>
                                {`${r().duration_ms}ms`}
                              </Text>
                            </View>
                            <Badge
                              size="sm"
                              variant={r().passed ? "info" : "danger"}
                              label={r().passed ? L("Passed", "通过") : L("Failed", "失败")}
                            />
                          </DisclosureButton>
                          <If when={!r().passed && expanded()}>
                            <View
                              style={{
                                paddingHorizontal: 10,
                                paddingVertical: 8,
                                gap: 4,
                                borderTopWidth: 1,
                                borderColor: colors.border,
                                backgroundColor: tints.danger,
                              }}
                            >
                              <Each of={r().failures} key={(_f, idx) => String(idx)}>
                                {(msg) => (
                                  <Text
                                    style={{ fontSize: 11.5, color: colors.danger, fontFamily: mono }}
                                  >
                                    {msg()}
                                  </Text>
                                )}
                              </Each>
                            </View>
                          </If>
                        </View>
                      );
                    }}
                  </Each>
                </View>
              </If>
            </View>
          </If>
          <If when={getWorkflowPaneTab() === "evals"}>
            <WorkflowEvalsPanel
              workflowName={currentWfCanonicalName()}
              fileStem={getWorkflowDetail()?.file_name?.replace(/\.md$/, "")}
            />
          </If>
            </View>
          </Scroll>
        </If>
      </View>
    </SplitPane>
  );
}
