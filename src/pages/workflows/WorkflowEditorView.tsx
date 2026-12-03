import { keymap, signal, Text, View } from "nsh";
import { TokenBudgetBadge } from "../../components/TokenBudgetView";
import { resolveWorkflowDiagnostics } from "../../components/workflow-builder/helpers";
import { WorkflowVisualBuilder } from "../../components/WorkflowVisualBuilder";
import { L } from "../../lib/i18n";
import { type DefaultEditorMode, getEditorFontSize } from "../../lib/preferences";
import { parsedToEditableDoc, serializeWorkflowMarkdown } from "../../lib/workflowSerializer";
import {
  buildBranchSnippet,
  buildLlmStepSnippet,
  buildLoopEvaluateSnippet,
  buildToolStepLines,
  insertStepIntoWorkflowMarkdown,
  upsertScheduleInFrontmatter,
} from "../../lib/workflowTemplates";
import {
  closeWorkflowEditor,
  getActiveWorkspaceId,
  getDefaultModel,
  getModels,
  getSecrets,
  getSelectedWorkflowName,
  getTools,
  getWorkflowDetail,
  getWorkflowDraft,
  getWorkflows,
  isSidebarOpen,
  reconnectMcpServer,
  selectSection,
  setSettingsTab,
  setSidebarOpen,
  validateWorkflowDraft,
} from "../../store/appStore";
import type { RunDetail } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  CodeEditor,
  colors,
  corner,
  DropdownMenu,
  duration,
  type EditorDiagnostic,
  Empty,
  hovered,
  Icon,
  IconButton,
  MenuRow,
  MenuSep,
  mono,
  PageBar,
  press,
  pushToast,
  Segmented,
  SplitPane,
  SplitPaneGroup,
  tints,
} from "../../ui";
import { WorkflowRunAndTestsPane } from "./WorkflowRunAndTestsPane";

export interface WorkflowEditorViewProps {
  viewMode: DefaultEditorMode;
  onChangeViewMode: (mode: DefaultEditorMode) => void;
  showTestRunner: boolean;
  onToggleTestRunner: () => void;
  isDirty: boolean;
  saving: boolean;
  onSave: () => void;
  onDraftChange: (nextText: string) => void;
  onApplySnippet: (nextMarkdown: string) => void;
  onOpenSaveTemplate: (source: {
    name: string;
    description?: string | null;
    markdown?: string;
  }) => void;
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
  liveDetail: RunDetail | null;
  onRun: () => void;
  onOpenSavePreset: () => void;
  onRunTests: (wfName: string, wsId: string) => void;
}

export function WorkflowEditorView(props: WorkflowEditorViewProps) {
  const reconnectingMcp = signal(false);
  const focusStepRequest = signal<{ stepId: string; seq: number } | null>(null);

  const allDiagnostics = () => getWorkflowDetail()?.diagnostics ?? [];
  const resolvedDiagnostics = () =>
    resolveWorkflowDiagnostics(allDiagnostics(), getWorkflowDetail()?.parsed);
  const firstDiagnosticTarget = () =>
    resolvedDiagnostics().find((r) => r.stepId !== null) ?? null;

  const locateStepInBuilder = (stepId: string) => {
    if (props.viewMode === "editor") {
      props.onChangeViewMode("visual");
    }
    focusStepRequest.set({ stepId, seq: (focusStepRequest()?.seq ?? 0) + 1 });
  };

  const editorDiagnostics = (): EditorDiagnostic[] =>
    allDiagnostics().map((d) => ({
      range: {
        start: { line: d.line, column: d.column },
        end: { line: d.end_line, column: Math.max(d.end_column, d.column + 1) },
      },
      severity: d.severity,
      message: `[${d.code}] ${d.message}`,
      code: d.code,
    }));

  const errorCount = () => allDiagnostics().filter((d) => d.severity === "error").length;
  const warningCount = () => allDiagnostics().filter((d) => d.severity === "warning").length;

  const unavailableMcpServers = (): string[] => {
    const names: string[] = [];
    const seen = new Set<string>();
    const re = /MCP server `([^`]+)`/;
    for (const d of allDiagnostics()) {
      if (d.code !== "MCP_SERVER_UNAVAILABLE") continue;
      const m = re.exec(d.message);
      const serverName = m?.[1]?.trim();
      if (serverName && !seen.has(serverName)) {
        seen.add(serverName);
        names.push(serverName);
      }
    }
    return names;
  };

  const hasOnlyMcpUnavailableDiags = (): boolean => {
    const diags = allDiagnostics();
    return diags.length > 0 && diags.every((d) => d.code === "MCP_SERVER_UNAVAILABLE");
  };

  const hasNoModelResolvedDiag = (): boolean =>
    allDiagnostics().some(
      (d) => d.code === "NO_MODEL_RESOLVED" || d.code === "UNKNOWN_DEFAULT_MODEL",
    );

  const fallthroughTargetStepId = (): string | null => {
    for (const d of allDiagnostics()) {
      if (d.code !== "BRANCH_FALLTHROUGH_RISK") continue;
      const m =
        /Branch step chain ending at `([^`]+)`/.exec(d.message) ||
        /Step `([^`]+)` in branch target/.exec(d.message);
      if (m?.[1]) return m[1];
    }
    return null;
  };

  const handleQuickFixFallthroughTerminal = () => {
    const targetId = fallthroughTargetStepId();
    const parsed = getWorkflowDetail()?.parsed;
    if (!targetId || !parsed) return;
    const doc = parsedToEditableDoc(parsed, getWorkflowDraft());
    const nextDoc = {
      ...doc,
      steps: doc.steps.map((s) =>
        s.id === targetId && s.type !== "end" && s.type !== "branch"
          ? { ...s, terminal: true, next: undefined }
          : s,
      ),
    };
    props.onApplySnippet(serializeWorkflowMarkdown(nextDoc));
  };

  const hasDisallowedStepFieldDiag = (): boolean =>
    Boolean(getWorkflowDetail()?.parsed) &&
    allDiagnostics().some((d) => d.code === "STEP_FIELD_NOT_ALLOWED");

  const handleQuickFixDisallowedFields = () => {
    const parsed = getWorkflowDetail()?.parsed;
    if (!parsed) return;
    const doc = parsedToEditableDoc(parsed, getWorkflowDraft());
    const disallowedPromptIds = new Set(
      doc.steps
        .filter((s) => s.type !== "llm" && s.type !== "end" && s.type !== "input")
        .map((s) => s.id),
    );
    const cleanedPrompts: Record<string, string> = {};
    for (const [k, v] of Object.entries(doc.prompts)) {
      if (!disallowedPromptIds.has(k)) {
        cleanedPrompts[k] = v;
      }
    }
    const cleanedSteps = doc.steps.map((s) =>
      s.type === "input"
        ? {
            ...s,
            foreach: undefined,
            item_var: undefined,
            concurrency: undefined,
            parallel: undefined,
            checkpoint_key: undefined,
            retry: undefined,
          }
        : s,
    );
    props.onApplySnippet(
      serializeWorkflowMarkdown({ ...doc, steps: cleanedSteps, prompts: cleanedPrompts }),
    );
  };

  const handleReconnectUnavailableMcp = async () => {
    const servers = unavailableMcpServers();
    if (servers.length === 0 || reconnectingMcp()) return;
    reconnectingMcp.set(true);
    const wsId = getActiveWorkspaceId();
    try {
      const failures: string[] = [];
      for (const srv of servers) {
        try {
          await reconnectMcpServer(srv, wsId);
        } catch (err) {
          failures.push(`${srv}: ${err instanceof Error ? err.message : String(err)}`);
        }
      }
      if (props.isDirty) {
        void validateWorkflowDraft(getWorkflowDraft(), getSelectedWorkflowName() ?? undefined);
      }
      if (failures.length > 0) {
        pushToast({
          title: L("Failed to reconnect MCP server", "重连 MCP 服务失败"),
          description: failures.join(" · "),
          tone: "danger",
        });
      }
    } finally {
      reconnectingMcp.set(false);
    }
  };

  const editorDisplayTitle = () =>
    getWorkflowDetail()?.parsed?.name?.trim() ||
    getWorkflowDetail()?.name ||
    getSelectedWorkflowName() ||
    "";

  return (
    <>
      <PageBar
        back={{ label: L("Workflows", "工作流"), onPress: closeWorkflowEditor }}
        title={editorDisplayTitle()}
        detail={
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
              minWidth: 0,
              flexShrink: 1,
            }}
          >
            <If when={Boolean(getWorkflowDetail()?.file_name)}>
              <Text
                style={{
                  flexShrink: 2,
                  minWidth: 0,
                  fontFamily: mono,
                  fontSize: 12,
                  color: colors.faint,
                  numberOfLines: 1,
                }}
              >
                {`workflows/${getWorkflowDetail()?.file_name ?? ""}`}
              </Text>
            </If>
            <If when={Boolean(getWorkflowDetail()?.parsed?.schedule?.enabled)}>
              <Badge
                size="sm"
                variant="info"
                label={getWorkflowDetail()!.parsed!.schedule!.expression}
              />
            </If>
            <TokenBudgetBadge
              status={getWorkflowDetail()?.token_budget_status}
              testID="wf-editor-budget-badge"
            />
            <If when={props.isDirty}>
              <Badge size="sm" variant="warn" label={L("unsaved", "未保存")} />
            </If>
            <Badge
              size="sm"
              variant={errorCount() > 0 ? "danger" : warningCount() > 0 ? "warn" : "neutral"}
              label={
                errorCount() > 0
                  ? L(`${errorCount()} errors`, `${errorCount()} 处错误`)
                  : warningCount() > 0
                    ? L(`${warningCount()} warnings`, `${warningCount()} 处警告`)
                    : L("valid", "通过")
              }
            />
          </View>
        }
        sidebarOpen={isSidebarOpen()}
        onOpenSidebar={() => setSidebarOpen(true)}
      >
        <>
          <Segmented
            size="small"
            value={props.viewMode}
            options={[
              { value: "visual", label: L("Visual", "可视化"), testID: "wf-view-visual" },
              { value: "split", label: L("Split", "分栏"), testID: "wf-view-split" },
              { value: "editor", label: L("Markdown", "源码"), testID: "wf-view-editor" },
            ]}
            onChange={props.onChangeViewMode}
          />
          <DropdownMenu
            placement="bottom"
            align="end"
            trigger={
              <View
                role="button"
                testID="wf-insert-snippet-btn"
                accessibilityLabel={L("Insert snippet", "插入片段")}
                hoverStyle={hovered()}
                activeStyle={{ transform: [{ scale: press.control }] }}
                style={{
                  height: 30,
                  paddingHorizontal: 10,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 5,
                  borderRadius: corner.control,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: colors.border,
                  transitionProperty: "background-color, transform",
                  transitionDuration: duration.settle,
                  transitionTimingFunction: "ease-out",
                }}
              >
                <Icon name="plus" size={14} tint={colors.text} />
                <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                  {L("Insert", "插入片段")}
                </Text>
              </View>
            }
          >
            <>
              <MenuRow
                icon="clock"
                label={L("Enable schedule (every 5m)", "开启定时调度 (every 5m)")}
                onSelect={() =>
                  props.onApplySnippet(upsertScheduleInFrontmatter(getWorkflowDraft(), "every 5m"))
                }
              />
              <MenuRow
                icon="bot"
                label={L("Insert LLM step", "插入 LLM 推理步骤")}
                onSelect={() => {
                  const snip = buildLlmStepSnippet(
                    (getWorkflowDetail()?.parsed?.steps ?? []).map((s) => s.id),
                  );
                  props.onApplySnippet(
                    insertStepIntoWorkflowMarkdown(
                      getWorkflowDraft(),
                      snip.stepLines,
                      snip.promptSection,
                    ),
                  );
                }}
              />
              <MenuRow
                icon="branch"
                label={L("Insert branch step", "插入条件分支 (branch)")}
                onSelect={() => {
                  const snip = buildBranchSnippet(
                    (getWorkflowDetail()?.parsed?.steps ?? []).map((s) => s.id),
                  );
                  props.onApplySnippet(
                    insertStepIntoWorkflowMarkdown(
                      getWorkflowDraft(),
                      snip.stepLines,
                      snip.promptSection,
                    ),
                  );
                }}
              />
              <MenuRow
                icon="refresh"
                label={L("Insert loop evaluate (+context)", "插入循环评估 (+上下文)")}
                onSelect={() => {
                  const snip = buildLoopEvaluateSnippet(
                    (getWorkflowDetail()?.parsed?.steps ?? []).map((s) => s.id),
                  );
                  props.onApplySnippet(
                    insertStepIntoWorkflowMarkdown(
                      getWorkflowDraft(),
                      snip.stepLines,
                      snip.promptSection,
                    ),
                  );
                }}
              />
              <If when={getTools().length > 0}>
                <MenuSep />
                <Each of={getTools()} key={(t) => t.name}>
                  {(tool) => (
                    <MenuRow
                      icon="tools"
                      label={
                        tool().display_name
                          ? `${tool().display_name} (${tool().name})`
                          : tool().name
                      }
                      onSelect={() =>
                        props.onApplySnippet(
                          insertStepIntoWorkflowMarkdown(
                            getWorkflowDraft(),
                            buildToolStepLines(
                              tool(),
                              (getWorkflowDetail()?.parsed?.steps ?? []).map((s) => s.id),
                            ),
                          ),
                        )
                      }
                    />
                  )}
                </Each>
              </If>
            </>
          </DropdownMenu>
          <IconButton
            icon="bookmark"
            size="sm"
            label={L("Save as template", "存为模板")}
            testID="wf-editor-save-template-btn"
            onPress={() =>
              props.onOpenSaveTemplate({
                name: getWorkflowDetail()?.parsed?.name ?? getSelectedWorkflowName() ?? "template",
                description: getWorkflowDetail()?.parsed?.description,
                markdown: getWorkflowDraft(),
              })
            }
          />
          <IconButton
            icon="panel-right"
            size="sm"
            selected={props.showTestRunner}
            label={L("Toggle Test Runner", "展开/收起调试运行")}
            testID="wf-toggle-runner-btn"
            onPress={props.onToggleTestRunner}
          />
          <Button
            size="sm"
            variant={props.isDirty ? "primary" : "outline"}
            icon="save"
            label={L("Save", "保存")}
            kbd={keymap.label("mod+s") || "⌘S"}
            loading={props.saving}
            testID="save-workflow-btn"
            onPress={props.onSave}
          />
        </>
      </PageBar>

      <SplitPaneGroup axis="horizontal">
        {/* Left: Visual Builder & Markdown Editor */}
        <SplitPane minSize={380} style={{ backgroundColor: colors.background }}>
          <If
            when={Boolean(getWorkflowDetail())}
            else={
              <Empty
                icon="workflow"
                title={L("Select a workflow", "选择工作流")}
                description={L(
                  "Choose a workflow file from Workflows to inspect or edit.",
                  "请从工作流列表中选择一个文件查看或编辑。",
                )}
                style={{ flex: 1 }}
              />
            }
          >
            <View style={{ flex: 1 }}>
              {/* Inline Diagnostics Banner */}
              <If when={allDiagnostics().length > 0}>
                <View
                  testID="wf-diagnostics-banner"
                  style={{
                    paddingHorizontal: 14,
                    paddingVertical: 10,
                    gap: 6,
                    borderBottomWidth: 1,
                    borderBottomColor:
                      errorCount() > 0 ? alpha(colors.danger, 0.25) : alpha(colors.warn, 0.25),
                    backgroundColor: errorCount() > 0 ? tints.danger : tints.warn,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Icon
                      name={errorCount() > 0 ? "alert" : "info"}
                      size={15}
                      tint={errorCount() > 0 ? colors.danger : colors.warn}
                    />
                    <Text
                      style={{
                        flex: 1,
                        fontSize: 13,
                        fontWeight: "600",
                        color: errorCount() > 0 ? colors.danger : colors.warn,
                      }}
                    >
                      {errorCount() > 0
                        ? L(
                            `${errorCount()} validation error(s) — fix before running`,
                            `发现 ${errorCount()} 处校验错误，请修复后再运行`,
                          )
                        : L(
                            `${warningCount()} validation warning(s)`,
                            `发现 ${warningCount()} 处校验警告`,
                          )}
                    </Text>
                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 6,
                        flexShrink: 0,
                      }}
                    >
                      <If when={Boolean(fallthroughTargetStepId())}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L(
                            `Set terminal on ${fallthroughTargetStepId()!}`,
                            `为 ${fallthroughTargetStepId()!} 设为终止`,
                          )}
                          testID="wf-diag-set-terminal-btn"
                          onPress={handleQuickFixFallthroughTerminal}
                        />
                      </If>
                      <If when={hasDisallowedStepFieldDiag()}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L("Remove disallowed fields", "一键移除无效字段")}
                          testID="wf-diag-clean-fields-btn"
                          onPress={handleQuickFixDisallowedFields}
                        />
                      </If>
                      <If when={hasNoModelResolvedDiag()}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L("Open model settings", "前往配置默认模型")}
                          testID="wf-diag-open-models-btn"
                          onPress={() => {
                            selectSection("settings");
                            setSettingsTab("models");
                          }}
                        />
                      </If>
                      <If when={unavailableMcpServers().length > 0}>
                        <Button
                          size="sm"
                          variant="outline"
                          icon="refresh"
                          label={
                            reconnectingMcp()
                              ? L("Reconnecting…", "重连中…")
                              : L("Reconnect MCP", "重连 MCP")
                          }
                          loading={reconnectingMcp()}
                          disabled={reconnectingMcp()}
                          testID="wf-banner-reconnect-mcp"
                          onPress={() => void handleReconnectUnavailableMcp()}
                        />
                      </If>
                      <If when={Boolean(firstDiagnosticTarget())}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L(
                            `Locate step #${firstDiagnosticTarget()!.stepIndex! + 1} (${firstDiagnosticTarget()!.stepId!})`,
                            `定位步骤 #${firstDiagnosticTarget()!.stepIndex! + 1} · ${firstDiagnosticTarget()!.stepId!}`,
                          )}
                          testID="wf-diag-locate-step-btn"
                          onPress={() => locateStepInBuilder(firstDiagnosticTarget()!.stepId!)}
                        />
                      </If>
                      <If when={props.viewMode !== "editor" && !hasOnlyMcpUnavailableDiags()}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L("Fix in Markdown", "前往源码修复")}
                          testID="wf-diag-fix-btn"
                          onPress={() => props.onChangeViewMode("editor")}
                        />
                      </If>
                    </View>
                  </View>

                  <View style={{ gap: 3, paddingLeft: 23 }}>
                    <Each
                      of={resolvedDiagnostics().slice(0, 3)}
                      key={(r, i) => `${r.diag.line}:${r.diag.code}:${i}`}
                    >
                      {(item) => {
                        const diag = () => item().diag;
                        const prefix = () =>
                          item().stepId !== null && item().stepIndex !== null
                            ? L(
                                `[Step #${item().stepIndex! + 1} ${item().stepId!}] `,
                                `[步骤 #${item().stepIndex! + 1} · ${item().stepId!}] `,
                              )
                            : "";
                        const lineText = () =>
                          `${prefix()}L${diag().line + 1} [${diag().code}] ${diag().message}`;
                        return (
                          <If
                            when={Boolean(item().stepId)}
                            else={
                              <Text
                                style={{
                                  fontFamily: mono,
                                  fontSize: 12,
                                  color: diag().severity === "error" ? colors.danger : colors.text,
                                  numberOfLines: 2,
                                }}
                              >
                                {lineText()}
                              </Text>
                            }
                          >
                            <View
                              role="button"
                              testID={`wf-diag-row-${item().stepId!}`}
                              accessibilityLabel={lineText()}
                              hoverStyle={{ opacity: 0.8 }}
                              onPress={() => locateStepInBuilder(item().stepId!)}
                              style={{ paddingVertical: 1 }}
                            >
                              <Text
                                style={{
                                  fontFamily: mono,
                                  fontSize: 12,
                                  color: diag().severity === "error" ? colors.danger : colors.text,
                                  numberOfLines: 2,
                                }}
                              >
                                {lineText()}
                              </Text>
                            </View>
                          </If>
                        );
                      }}
                    </Each>
                    <If when={allDiagnostics().length > 3}>
                      <Text style={{ fontSize: 11.5, color: colors.muted }}>
                        {L(
                          `+${allDiagnostics().length - 3} more diagnostic(s)…`,
                          `另有 ${allDiagnostics().length - 3} 条诊断信息…`,
                        )}
                      </Text>
                    </If>
                  </View>
                </View>
              </If>

              <If when={props.viewMode === "visual"}>
                <WorkflowVisualBuilder
                  detail={getWorkflowDetail()}
                  rawMarkdown={getWorkflowDraft()}
                  models={getModels()}
                  defaultModel={getDefaultModel()}
                  secrets={getSecrets()}
                  tools={getTools()}
                  workflows={getWorkflows()}
                  budgetStatus={getWorkflowDetail()?.token_budget_status}
                  focusStepRequest={focusStepRequest()}
                  onChangeMarkdown={props.onDraftChange}
                  onSwitchToMarkdown={() => props.onChangeViewMode("editor")}
                />
              </If>

              <If when={props.viewMode === "split"}>
                <SplitPaneGroup axis="vertical">
                  <SplitPane minSize={200} style={{ backgroundColor: colors.background }}>
                    <CodeEditor
                      flex
                      language="markdown"
                      fontSize={getEditorFontSize()}
                      value={getWorkflowDraft()}
                      diagnostics={editorDiagnostics()}
                      onChange={props.onDraftChange}
                    />
                  </SplitPane>
                  <SplitPane size={340} minSize={180} style={{ backgroundColor: colors.background }}>
                    <WorkflowVisualBuilder
                      compact
                      detail={getWorkflowDetail()}
                      rawMarkdown={getWorkflowDraft()}
                      models={getModels()}
                      defaultModel={getDefaultModel()}
                      secrets={getSecrets()}
                      tools={getTools()}
                      workflows={getWorkflows()}
                      budgetStatus={getWorkflowDetail()?.token_budget_status}
                      focusStepRequest={focusStepRequest()}
                      onChangeMarkdown={props.onDraftChange}
                      onSwitchToMarkdown={() => props.onChangeViewMode("editor")}
                    />
                  </SplitPane>
                </SplitPaneGroup>
              </If>

              <If when={props.viewMode === "editor"}>
                <CodeEditor
                  testID="wf-markdown-editor"
                  flex
                  language="markdown"
                  fontSize={getEditorFontSize()}
                  value={getWorkflowDraft()}
                  diagnostics={editorDiagnostics()}
                  onChange={props.onDraftChange}
                />
              </If>
            </View>
          </If>
        </SplitPane>

        {/* Right: Collapsible Test Runner + Live Output */}
        <If when={props.showTestRunner}>
          <WorkflowRunAndTestsPane
            inputMode={props.inputMode}
            onChangeInputMode={props.onChangeInputMode}
            formFields={props.formFields}
            onChangeFormFields={props.onChangeFormFields}
            rawJson={props.rawJson}
            onChangeRawJson={props.onChangeRawJson}
            sessionId={props.sessionId}
            onChangeSessionId={props.onChangeSessionId}
            advancedOpen={props.advancedOpen}
            onToggleAdvanced={props.onToggleAdvanced}
            running={props.running}
            errorCount={errorCount()}
            liveDetail={props.liveDetail}
            onRun={props.onRun}
            onOpenSavePreset={props.onOpenSavePreset}
            onRunTests={props.onRunTests}
          />
        </If>
      </SplitPaneGroup>
    </>
  );
}
