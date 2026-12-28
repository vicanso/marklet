import { computed, Scroll, signal, Text, View } from "nsh";
import { isAvailable as desktopAvailable } from "nsh/desktop";
import { TokenBudgetBadge } from "../../components/TokenBudgetView";
import {
  cleanDisallowedFieldsInDoc,
  type DiagnosticNodeTarget,
  type DiagnosticQuickFix,
  hasNonVisualizableDiagnostics,
  resolveDiagnosticInfo,
  type ResolvedDiagnosticInfo,
} from "../../components/workflow-builder/inspector/inlineDiagnostics";
import type { ConfigureTarget } from "../../components/workflow-builder/inspector/WorkflowConfigurePanel";
import { WorkflowTestsWorkbench } from "../../components/workflow-builder/inspector/WorkflowTestsWorkbench";
import { WorkflowVisualBuilder } from "../../components/WorkflowVisualBuilder";
import {
  exportTextWithSaveDialog,
  joinLocalPath,
  openLocalPath,
  revealLocalPath,
  trashLocalPath,
} from "../../lib/desktopFiles";
import { L } from "../../lib/i18n";
import { getEditorFontSize } from "../../lib/preferences";
import { parsedToEditableDoc, serializeWorkflowMarkdown } from "../../lib/workflowSerializer";
import {
  buildBranchSnippet,
  buildLlmStepSnippet,
  buildLoopEvaluateSnippet,
  buildToolStepLines,
  insertStepIntoWorkflowMarkdown,
} from "../../lib/workflowTemplates";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { RunDetail, StepDefinition } from "../../store/types";
import {
  ActionSurface,
  actionShortcutLabel,
  alpha,
  APP_ACTIONS,
  Badge,
  Button,
  CodeEditor,
  colors,
  confirmDestructiveAction,
  corner,
  DropdownMenu,
  type EditorDiagnostic,
  Empty,
  Icon,
  IconButton,
  MenuRow,
  MenuSep,
  mono,
  PageBar,
  Popover,
  pushToast,
  Segmented,
  SplitPane,
  SplitPaneGroup,
  tints,
} from "../../ui";
import { WorkflowEvalsPanel } from "./WorkflowEvalsPanel";
import { WorkflowRunAndTestsPane } from "./WorkflowRunAndTestsPane";

export type EditorTopTab = "flow" | "tests" | "evals";
export type EditorViewMode = "visual" | "editor";
export type EditorPanelMode = "configure" | "debug";
export type DebugSubMode = "single" | "chat";

export interface WorkflowEditorViewProps {
  topTab: EditorTopTab;
  onChangeTopTab: (tab: EditorTopTab) => void;
  viewMode: EditorViewMode;
  onChangeViewMode: (mode: EditorViewMode) => void;
  panelMode: EditorPanelMode;
  onChangePanelMode: (mode: EditorPanelMode) => void;
  debugSubMode: DebugSubMode;
  onChangeDebugSubMode: (mode: DebugSubMode) => void;
  selectedTarget: ConfigureTarget;
  onSelectTarget: (target: ConfigureTarget) => void;
  debugStepInspectActive: boolean;
  onClearDebugStepInspect: () => void;
  highlightedTestCase?: string | null;
  onDismissTestHighlight?: () => void;
  highlightedEvalCase?: string | null;
  onDismissEvalHighlight?: () => void;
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
  running: boolean;
  liveDetail: RunDetail | null;
  onRun: () => void;
  onOpenSavePreset: () => void;
  onRunTests: (wfName: string, wsId: string) => void;
  onSavedTest: (caseName: string) => void;
  onSavedEval: (caseId: string) => void;
}

export function WorkflowEditorView(props: WorkflowEditorViewProps) {
  const store = useWorkbenchStore();
  const problemsOpen = signal(false);
  const reconnectingMcp = signal(false);
  const resumingAutorun = signal(false);
  const focusTargetRequest = signal<{ target: ConfigureTarget; seq: number } | null>(null);

  const allDiagnostics = () => store.workflows.selectedWorkflow()?.diagnostics ?? [];
  const parsedWorkflow = () => store.workflows.selectedWorkflow()?.parsed ?? null;

  const resolvedDiagnostics = computed<ResolvedDiagnosticInfo[]>(() =>
    allDiagnostics().map((d) => resolveDiagnosticInfo(d, parsedWorkflow())),
  );

  const editorDiagnostics = computed<EditorDiagnostic[]>(() =>
    allDiagnostics().map((d) => ({
      range: {
        start: { line: d.line, column: d.column },
        end: { line: d.end_line, column: Math.max(d.end_column, d.column + 1) },
      },
      severity: d.severity,
      message: `[${d.code}] ${d.message}`,
      code: d.code,
    })),
  );

  const errorCount = computed(() =>
    allDiagnostics().filter((d) => d.severity === "error").length,
  );
  const nonVisualizable = computed(() =>
    hasNonVisualizableDiagnostics(allDiagnostics(), parsedWorkflow()),
  );

  const currentWfCanonicalName = () =>
    store.workflows.selectedWorkflow()?.parsed?.name || store.workflows.selectedWorkflowName() || "";

  const currentFileStem = () =>
    store.workflows.selectedWorkflow()?.file_name?.replace(/\.md$/, "");

  const activeWorkflowFilePath = (): string | null => {
    const detail = store.workflows.selectedWorkflow();
    const fileName = detail?.file_name?.trim();
    if (!fileName) return null;
    const ws = store.workspaces.items().find((w) => w.id === store.workspaces.activeWorkspaceId());
    if (!ws?.path) return null;
    return joinLocalPath(ws.path, `workflows/${fileName}`);
  };

  const handleTrashWorkflowFile = async () => {
    const filePath = activeWorkflowFilePath();
    if (!filePath) return;
    const label = store.workflows.selectedWorkflow()?.file_name ?? filePath;
    const confirmed = await confirmDestructiveAction({
      title: L("Move workflow to Trash?", "将工作流移到废纸篓？"),
      description: L(
        `Moves "${label}" to the system Trash so you can restore it later if needed.`,
        `将「${label}」移到系统废纸篓，稍后如有需要可从废纸篓恢复。`,
      ),
      confirmLabel: L("Move to Trash", "移到废纸篓"),
    });
    if (!confirmed) return;
    const trashed = await trashLocalPath(filePath);
    if (!trashed) return;
    await store.workflows.refresh();
    store.workflows.closeEditor();
  };

  const testCaseCount = computed(() => {
    const selected = store.workflows.selectedWorkflowName();
    const canonical = currentWfCanonicalName();
    const stem = currentFileStem();
    const suite = store.quality.testSuites().find(
      (s) =>
        (canonical && s.workflow === canonical) ||
        (selected && s.workflow === selected) ||
        (stem && s.file_name === `${stem}.test.yaml`),
    );
    return suite?.cases.length ?? 0;
  });

  const evalCaseCount = computed(() => {
    const selected = store.workflows.selectedWorkflowName();
    const canonical = currentWfCanonicalName();
    const stem = currentFileStem();
    const suite = store.quality.evalSuites().find(
      (s) =>
        (canonical && s.workflow === canonical) ||
        (selected && s.workflow === selected) ||
        (stem && s.file_name === `${stem}.eval.yaml`),
    );
    return suite?.cases.length ?? 0;
  });

  const locateDiagnosticTarget = (info: ResolvedDiagnosticInfo) => {
    problemsOpen.set(false);
    props.onChangeTopTab("flow");

    if (info.nonVisualizable || info.target.kind === "source") {
      props.onChangeViewMode("editor");
      return;
    }

    if (props.viewMode !== "visual") {
      props.onChangeViewMode("visual");
    }

    const nextTarget: ConfigureTarget =
      info.target.kind === "step"
        ? { kind: "step", stepId: info.target.stepId }
        : { kind: info.target.kind };

    props.onSelectTarget(nextTarget);
    props.onChangePanelMode("configure");
    focusTargetRequest.set({
      target: nextTarget,
      seq: (focusTargetRequest()?.seq ?? 0) + 1,
    });
  };

  const handleReconnectMcp = async (serverName: string) => {
    if (!serverName || reconnectingMcp()) return;
    reconnectingMcp.set(true);
    const wsId = store.workspaces.activeWorkspaceId();
    try {
      await store.catalog.reconnectMcpServer(serverName, wsId);
      if (props.isDirty) {
        void store.workflows.validateDraft(
          store.workflows.draft(),
          store.workflows.selectedWorkflowName() ?? undefined,
        );
      }
    } catch (err) {
      pushToast({
        title: L("Failed to reconnect MCP server", "重连 MCP 服务失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      reconnectingMcp.set(false);
    }
  };

  const handleExternalQuickFix = (fix: DiagnosticQuickFix) => {
    if (fix.kind === "open_model_settings") {
      store.shell.selectSection("settings");
      store.shell.setSettingsTab("models");
      return;
    }
    if (fix.kind === "reconnect_mcp") {
      void handleReconnectMcp(fix.serverName);
      return;
    }
    if (fix.kind === "remove_disallowed_fields") {
      const parsed = parsedWorkflow();
      if (!parsed) return;
      const doc = parsedToEditableDoc(parsed, store.workflows.draft());
      props.onApplySnippet(serializeWorkflowMarkdown(cleanDisallowedFieldsInDoc(doc, fix.targetStepId)));
    }
  };

  const debugInspectedStep = (): { step: StepDefinition; stepIndex: number } | null => {
    const target = props.selectedTarget;
    if (!props.debugStepInspectActive || target.kind !== "step") return null;
    const parsed = parsedWorkflow();
    if (!parsed) return null;
    const idx = parsed.steps.findIndex((s) => s.id === target.stepId);
    if (idx < 0) return null;
    return { step: parsed.steps[idx], stepIndex: idx };
  };

  const problemTargetId = (t: DiagnosticNodeTarget): string =>
    t.kind === "step" ? t.stepId : t.kind;

  const openWorkflowConfigureFromDebug = () => {
    props.onClearDebugStepInspect();
    props.onChangeViewMode("visual");
    props.onSelectTarget({ kind: "workflow" });
    props.onChangePanelMode("configure");
  };

  const editorDisplayTitle = () =>
    store.workflows.selectedWorkflow()?.parsed?.title?.trim() ||
    store.workflows.selectedWorkflow()?.parsed?.name?.trim() ||
    store.workflows.selectedWorkflow()?.name ||
    store.workflows.selectedWorkflowName() ||
    "";

  const renderDebugPanel = () => (
    <WorkflowRunAndTestsPane
      debugSubMode={props.debugSubMode}
      onChangeDebugSubMode={props.onChangeDebugSubMode}
      inputMode={props.inputMode}
      onChangeInputMode={props.onChangeInputMode}
      formFields={props.formFields}
      onChangeFormFields={props.onChangeFormFields}
      rawJson={props.rawJson}
      onChangeRawJson={props.onChangeRawJson}
      running={props.running}
      errorCount={errorCount()}
      liveDetail={props.liveDetail}
      inspectedStep={debugInspectedStep()}
      onClearInspectedStep={props.onClearDebugStepInspect}
      onBackToConfigure={() => {
        props.onClearDebugStepInspect();
        props.onChangePanelMode("configure");
      }}
      onOpenWorkflowConfigure={openWorkflowConfigureFromDebug}
      onRun={props.onRun}
      onOpenSavePreset={props.onOpenSavePreset}
      onSavedTest={props.onSavedTest}
      onSavedEval={props.onSavedEval}
    />
  );

  return (
    <>
      <PageBar
        back={{ label: L("Workflows", "工作流"), onPress: () => store.workflows.closeEditor() }}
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
            <If when={Boolean(store.workflows.selectedWorkflow()?.file_name)}>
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
                {`workflows/${store.workflows.selectedWorkflow()?.file_name ?? ""}`}
              </Text>
            </If>
            <TokenBudgetBadge
              status={store.workflows.selectedWorkflow()?.token_budget_status}
              testID="wf-editor-budget-badge"
            />
            <If when={props.isDirty}>
              <Badge size="sm" variant="warn" label={L("unsaved", "未保存")} />
            </If>
            <If
              when={allDiagnostics().length > 0}
              else={<Badge size="sm" variant="neutral" label={L("valid", "通过")} />}
            >
              <Popover
                open={problemsOpen()}
                onOpenChange={(open) => problemsOpen.set(open)}
                placement="bottom"
                align="start"
                minWidth={320}
                maxWidth={460}
                padding={12}
                testID="wf-problems-popover"
                contentTestID="wf-problems-popover-content"
                accessibilityLabel={L("Workflow problems", "工作流问题列表")}
                trigger={
                  <Button
                    size="sm"
                    variant="outline"
                    icon="alert"
                    tone={errorCount() > 0 ? "danger" : undefined}
                    label={L(
                      `${allDiagnostics().length} ${allDiagnostics().length === 1 ? "problem" : "problems"}`,
                      `${allDiagnostics().length} 个问题`,
                    )}
                    expanded={problemsOpen()}
                    hasPopup
                    testID="wf-problems-badge"
                  />
                }
              >
                <View style={{ gap: 8 }}>
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
                      {L(
                        `${allDiagnostics().length} ${allDiagnostics().length === 1 ? "problem" : "problems"}`,
                        `共 ${allDiagnostics().length} 个问题`,
                      )}
                    </Text>
                    <If when={nonVisualizable() && props.viewMode !== "editor"}>
                      <Button
                        size="sm"
                        variant="ghost"
                        icon="edit"
                        label={L("View in source", "在源码中查看")}
                        testID="wf-view-in-source-btn"
                        onPress={() => {
                          problemsOpen.set(false);
                          props.onChangeTopTab("flow");
                          props.onChangeViewMode("editor");
                        }}
                      />
                    </If>
                  </View>

                  <View style={{ gap: 4 }}>
                    <Each
                      of={resolvedDiagnostics()}
                      key={(item, idx) => `${item.diag.line}:${item.diag.code}:${idx}`}
                    >
                      {(item) => {
                        const isErr = () => item().diag.severity === "error";
                        return (
                          <ActionSurface
                            testID={`wf-problem-item-${problemTargetId(item().target)}`}
                            accessibilityLabel={item().diag.message}
                            hoverStyle={{ backgroundColor: alpha(colors.text, 0.05) }}
                            onPress={() => locateDiagnosticTarget(item())}
                            style={{
                              paddingHorizontal: 8,
                              paddingVertical: 7,
                              borderRadius: corner.item,
                              borderWidth: 1,
                              borderColor: isErr()
                                ? alpha(colors.danger, 0.25)
                                : alpha(colors.warn, 0.3),
                              backgroundColor: isErr()
                                ? alpha(colors.danger, 0.06)
                                : tints.warn,
                              gap: 4,
                            }}
                          >
                            <>
                              <View
                                style={{
                                  flexDirection: "row",
                                  alignItems: "center",
                                  justifyContent: "space-between",
                                  gap: 6,
                                }}
                              >
                                <Badge
                                  size="sm"
                                  variant={isErr() ? "danger" : "warn"}
                                  label={item().targetLabel}
                                />
                                <Text style={{ fontSize: 11, color: colors.muted }}>
                                  {item().nonVisualizable
                                    ? L("Source", "源码")
                                    : L("Go to field", "定位配置")}
                                </Text>
                              </View>
                              <Text
                                style={{
                                  fontSize: 12,
                                  lineHeight: 17,
                                  color: isErr() ? colors.danger : colors.text,
                                }}
                              >
                                {item().diag.message}
                              </Text>
                            </>
                          </ActionSurface>
                        );
                      }}
                    </Each>
                  </View>
                </View>
              </Popover>
            </If>
          </View>
        }
        sidebarOpen={store.shell.sidebarOpen()}
        onOpenSidebar={() => store.shell.setSidebarOpen(true)}
      >
        <>
          <Segmented
            size="small"
            value={props.topTab}
            accessibilityLabel={L("Editor workspace tabs", "编辑器顶层页面")}
            options={[
              { value: "flow", label: L("Flow", "编排"), testID: "wf-top-tab-flow" },
              {
                value: "tests",
                label: L("Tests", "测试"),
                count: testCaseCount() > 0 ? testCaseCount() : undefined,
                testID: "wf-top-tab-tests",
              },
              {
                value: "evals",
                label: L("Evals", "评测"),
                count: evalCaseCount() > 0 ? evalCaseCount() : undefined,
                testID: "wf-top-tab-evals",
              },
            ]}
            onChange={props.onChangeTopTab}
          />

          <If when={props.topTab === "flow"}>
            <Segmented
              size="small"
              value={props.viewMode}
              accessibilityLabel={L("Flow editor mode", "编排编辑模式")}
              options={[
                { value: "visual", label: L("Visual", "可视化"), testID: "wf-view-visual" },
                { value: "editor", label: L("Source", "源码"), testID: "wf-view-source" },
              ]}
              onChange={props.onChangeViewMode}
            />
          </If>

          <If when={props.topTab === "flow" && props.viewMode === "editor"}>
            <DropdownMenu
              placement="bottom"
              align="end"
              trigger={
                <Button
                  size="sm"
                  variant="outline"
                  icon="plus"
                  hasPopup
                  testID="wf-insert-snippet-btn"
                  label={L("Insert", "插入片段")}
                  accessibilityLabel={L("Insert snippet", "插入片段")}
                />
              }
            >
              <>
                <MenuRow
                  icon="bot"
                  label={L("Insert LLM step", "插入 LLM 推理步骤")}
                  onSelect={() => {
                    const snip = buildLlmStepSnippet(
                      (store.workflows.selectedWorkflow()?.parsed?.steps ?? []).map((s) => s.id),
                    );
                    props.onApplySnippet(
                      insertStepIntoWorkflowMarkdown(
                        store.workflows.draft(),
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
                      (store.workflows.selectedWorkflow()?.parsed?.steps ?? []).map((s) => s.id),
                    );
                    props.onApplySnippet(
                      insertStepIntoWorkflowMarkdown(
                        store.workflows.draft(),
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
                      (store.workflows.selectedWorkflow()?.parsed?.steps ?? []).map((s) => s.id),
                    );
                    props.onApplySnippet(
                      insertStepIntoWorkflowMarkdown(
                        store.workflows.draft(),
                        snip.stepLines,
                        snip.promptSection,
                      ),
                    );
                  }}
                />
                <If when={store.catalog.tools().length > 0}>
                  <MenuSep />
                  <Each of={store.catalog.tools()} key={(t) => t.name}>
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
                              store.workflows.draft(),
                              buildToolStepLines(
                                tool(),
                                (store.workflows.selectedWorkflow()?.parsed?.steps ?? []).map((s) => s.id),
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
          </If>

          <IconButton
            icon="activity"
            size="sm"
            label={L("Run history", "运行记录")}
            testID="wf-editor-runs-btn"
            onPress={() => {
              const name = currentWfCanonicalName();
              if (name) void store.shell.openWorkflowRunHistory(name);
            }}
          />
          <IconButton
            icon="bookmark"
            size="sm"
            label={L("Save as template", "存为模板")}
            testID="wf-editor-save-template-btn"
            onPress={() =>
              props.onOpenSaveTemplate({
                name: store.workflows.selectedWorkflow()?.parsed?.name ?? store.workflows.selectedWorkflowName() ?? "template",
                description: store.workflows.selectedWorkflow()?.parsed?.description,
                markdown: store.workflows.draft(),
              })
            }
          />
          <If when={desktopAvailable && Boolean(store.workflows.selectedWorkflow())}>
            <DropdownMenu
              placement="bottom"
              align="end"
              trigger={
                <IconButton
                  icon="more"
                  size="sm"
                  hasPopup
                  testID="wf-editor-file-menu-btn"
                  label={L("Workflow file actions", "工作流文件操作")}
                />
              }
            >
              <>
                <If when={Boolean(activeWorkflowFilePath())}>
                  <MenuRow
                    icon="folder"
                    testID="wf-reveal-file-item"
                    label={L("Reveal in File Manager", "在文件管理器中显示")}
                    onSelect={() => {
                      const p = activeWorkflowFilePath();
                      if (p) void revealLocalPath(p);
                    }}
                  />
                  <MenuRow
                    icon="popout"
                    testID="wf-open-external-item"
                    label={L("Open in External Editor", "使用外部编辑器打开")}
                    onSelect={() => {
                      const p = activeWorkflowFilePath();
                      if (p) void openLocalPath(p);
                    }}
                  />
                </If>
                <MenuRow
                  icon="download"
                  testID="wf-export-md-item"
                  label={L("Export Markdown Copy…", "导出 Markdown 副本…")}
                  onSelect={() => {
                    const name = store.workflows.selectedWorkflow()?.file_name?.trim() ||
                      `${currentWfCanonicalName() || "workflow"}.md`;
                    const ws = store.workspaces.items().find((w) => w.id === store.workspaces.activeWorkspaceId());
                    void exportTextWithSaveDialog({
                      fileName: name.endsWith(".md") ? name : `${name}.md`,
                      directory: ws?.path ? joinLocalPath(ws.path, "workflows") : undefined,
                      content: store.workflows.draft(),
                    });
                  }}
                />
                <If when={Boolean(activeWorkflowFilePath())}>
                  <MenuSep />
                  <MenuRow
                    icon="trash"
                    danger
                    testID="wf-trash-file-item"
                    label={L("Move Workflow to Trash…", "移到废纸篓…")}
                    onSelect={() => void handleTrashWorkflowFile()}
                  />
                </If>
              </>
            </DropdownMenu>
          </If>
          <Button
            size="sm"
            variant="outline"
            icon="sparkles"
            label={L("Evolve", "优化")}
            testID="wf-editor-evolve-btn"
            disabled={!currentWfCanonicalName()}
            onPress={() => {
              const name = currentWfCanonicalName();
              if (!name) return;
              store.evolution.openEvolveDialog({
                workspaceId: store.workspaces.activeWorkspaceId(),
                workflowName: name,
              });
            }}
          />
          <Button
            size="sm"
            variant="outline"
            icon="history"
            label={L("Revisions", "修订历史")}
            testID="wf-editor-revisions-btn"
            onPress={() =>
              store.evolution.openRevisionsDialog({
                workspaceId: store.workspaces.activeWorkspaceId(),
                workflowName: currentWfCanonicalName() || undefined,
              })
            }
          />
          <Button
            size="sm"
            variant={props.isDirty ? "primary" : "outline"}
            icon="save"
            label={L("Save", "保存")}
            kbd={actionShortcutLabel(APP_ACTIONS.saveWorkflow, "mod+s")}
            loading={props.saving}
            testID="save-workflow-btn"
            onPress={props.onSave}
          />
        </>
      </PageBar>

      {/* Auto-run Suspension Banner */}
      <If when={Boolean(store.workflows.selectedWorkflow()?.autorun_state?.suspended)}>
        {() => {
          const st = () => store.workflows.selectedWorkflow()!.autorun_state!;
          const wfName = () => currentWfCanonicalName();
          return (
            <View
              testID="wf-editor-autorun-suspended-banner"
              style={{
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                flexWrap: "wrap",
                gap: 10,
                paddingHorizontal: 16,
                paddingVertical: 10,
                borderBottomWidth: 1,
                borderBottomColor: alpha(colors.danger, 0.3),
                backgroundColor: tints.danger,
              }}
            >
              <View style={{ flex: 1, minWidth: 220, gap: 2 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Icon name="alert" size={14} tint={colors.danger} />
                  <Text style={{ fontSize: 13, fontWeight: "600", color: colors.danger }}>
                    {L(
                      `Auto-run suspended after ${st().consecutive_failures} consecutive failures`,
                      `连续失败 ${st().consecutive_failures} 次，已挂起自动运行`,
                    )}
                  </Text>
                </View>
                <If when={Boolean(st().last_failure_error)}>
                  <Text style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}>
                    {st().last_failure_error!}
                  </Text>
                </If>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <Button
                  size="sm"
                  variant="primary"
                  icon="sparkles"
                  label={L("Evolve Fix", "生成修复候选")}
                  testID="wf-editor-suspended-evolve-btn"
                  onPress={() =>
                    store.evolution.openEvolveDialog({
                      workspaceId: store.workspaces.activeWorkspaceId(),
                      workflowName: wfName(),
                      seedRunId: st().last_failure_trace_id ?? undefined,
                      requirement: st().last_failure_error
                        ? L(
                            `Fix recurring auto-run failure: ${st().last_failure_error}`,
                            `修复自动运行连续失败问题：${st().last_failure_error}`,
                          )
                        : L(
                            "Investigate and fix the recurring auto-run failure.",
                            "排查并修复导致自动运行连续失败的问题。",
                          ),
                    })
                  }
                />
                <Button
                  size="sm"
                  variant="ghost"
                  icon="history"
                  label={L("Revisions", "修订历史")}
                  testID="wf-editor-suspended-revisions-btn"
                  onPress={() =>
                    store.evolution.openRevisionsDialog({
                      workspaceId: store.workspaces.activeWorkspaceId(),
                      workflowName: wfName(),
                    })
                  }
                />
                <Button
                  size="sm"
                  variant="outline"
                  label={L("Resume", "恢复自动运行")}
                  testID="wf-editor-suspended-resume-btn"
                  loading={resumingAutorun()}
                  onPress={() => {
                    if (resumingAutorun()) return;
                    resumingAutorun.set(true);
                    void store.workflows
                      .resumeAutorun(wfName(), store.workspaces.activeWorkspaceId())
                      .finally(() => resumingAutorun.set(false));
                  }}
                />
              </View>
            </View>
          );
        }}
      </If>

      {/* Top-Level Body */}
      <If when={props.topTab === "flow"}>
        <If
          when={Boolean(store.workflows.selectedWorkflow())}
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
          <If
            when={props.viewMode === "visual"}
            else={
              <SplitPaneGroup axis="horizontal">
                <SplitPane minSize={380} style={{ backgroundColor: colors.background }}>
                  <View style={{ flex: 1 }}>
                    <If when={allDiagnostics().length > 0}>
                      <View
                        testID="wf-source-diagnostics-strip"
                        style={{
                          paddingHorizontal: 14,
                          paddingVertical: 8,
                          gap: 4,
                          borderBottomWidth: 1,
                          borderBottomColor: colors.line,
                          backgroundColor: errorCount() > 0 ? alpha(colors.danger, 0.06) : tints.warn,
                        }}
                      >
                        <Each
                          of={allDiagnostics().slice(0, 5)}
                          key={(d, i) => `${d.line}:${d.code}:${i}`}
                        >
                          {(diag) => (
                            <Text
                              style={{
                                fontFamily: mono,
                                fontSize: 12,
                                color:
                                  diag().severity === "error" ? colors.danger : colors.warn,
                              }}
                            >
                              {`L${diag().line + 1} [${diag().code}] ${diag().message}`}
                            </Text>
                          )}
                        </Each>
                      </View>
                    </If>
                    <CodeEditor
                      testID="wf-markdown-editor"
                      flex
                      language="markdown"
                      fontSize={getEditorFontSize()}
                      value={store.workflows.draft()}
                      diagnostics={editorDiagnostics()}
                      onChange={props.onDraftChange}
                    />
                  </View>
                </SplitPane>
                <SplitPane
                  size={400}
                  minSize={340}
                  maxSize={520}
                  style={{ backgroundColor: colors.surface }}
                >
                  <WorkflowRunAndTestsPane
                    debugSubMode={props.debugSubMode}
                    onChangeDebugSubMode={props.onChangeDebugSubMode}
                    inputMode={props.inputMode}
                    onChangeInputMode={props.onChangeInputMode}
                    formFields={props.formFields}
                    onChangeFormFields={props.onChangeFormFields}
                    rawJson={props.rawJson}
                    onChangeRawJson={props.onChangeRawJson}
                    running={props.running}
                    errorCount={errorCount()}
                    liveDetail={props.liveDetail}
                    onRun={props.onRun}
                    onOpenSavePreset={props.onOpenSavePreset}
                    onSavedTest={props.onSavedTest}
                    onSavedEval={props.onSavedEval}
                  />
                </SplitPane>
              </SplitPaneGroup>
            }
          >
            <WorkflowVisualBuilder
              detail={store.workflows.selectedWorkflow()}
              rawMarkdown={store.workflows.draft()}
              models={store.catalog.models()}
              defaultModel={store.catalog.defaultModel()}
              secrets={store.catalog.secrets()}
              tools={store.catalog.tools()}
              workflows={store.workflows.items()}
              budgetStatus={store.workflows.selectedWorkflow()?.token_budget_status}
              selectedTarget={props.selectedTarget}
              onSelectTarget={props.onSelectTarget}
              panelMode={props.panelMode}
              onChangePanelMode={props.onChangePanelMode}
              focusTargetRequest={focusTargetRequest()}
              onClearFocusTarget={() => focusTargetRequest.set(null)}
              liveRunDetail={props.liveDetail}
              onChangeMarkdown={props.onDraftChange}
              onSwitchToMarkdown={() => props.onChangeViewMode("editor")}
              onApplyQuickFix={handleExternalQuickFix}
              renderDebugPanel={renderDebugPanel}
            />
          </If>
        </If>
      </If>

      <If when={props.topTab === "tests"}>
        <Scroll style={{ flex: 1 }}>
          <View
            style={{
              maxWidth: 980,
              width: "100%",
              alignSelf: "center",
              padding: 24,
            }}
          >
            <WorkflowTestsWorkbench
              highlightedCaseName={props.highlightedTestCase}
              onDismissHighlight={props.onDismissTestHighlight}
              onRunTests={props.onRunTests}
            />
          </View>
        </Scroll>
      </If>

      <If when={props.topTab === "evals"}>
        <Scroll style={{ flex: 1 }}>
          <View
            style={{
              maxWidth: 980,
              width: "100%",
              alignSelf: "center",
              padding: 24,
              gap: 14,
            }}
          >
            <If when={Boolean(props.highlightedEvalCase)}>
              <View
                testID="wf-evals-highlighted-banner"
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  paddingHorizontal: 12,
                  paddingVertical: 8,
                  borderRadius: corner.item,
                  borderWidth: 1,
                  borderColor: alpha(colors.info, 0.3),
                  backgroundColor: tints.info,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flex: 1 }}>
                  <Badge size="sm" variant="accent" label={L("New", "新增")} />
                  <Text style={{ fontSize: 12.5, color: colors.info, flex: 1 }}>
                    {L(
                      `Added new eval case: ${props.highlightedEvalCase}`,
                      `已加入新评测用例：${props.highlightedEvalCase}`,
                    )}
                  </Text>
                </View>
                <If when={Boolean(props.onDismissEvalHighlight)}>
                  <Button
                    size="sm"
                    variant="ghost"
                    label={L("Dismiss", "知道了")}
                    onPress={() => props.onDismissEvalHighlight?.()}
                  />
                </If>
              </View>
            </If>
            <WorkflowEvalsPanel
              workflowName={currentWfCanonicalName()}
              fileStem={currentFileStem()}
            />
          </View>
        </Scroll>
      </If>
    </>
  );
}
