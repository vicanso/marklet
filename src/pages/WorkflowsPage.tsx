import { cleanup, effect, keymap, signal, View } from "nsh";
import {
  buildPayloadFromSchemaValues,
  initSchemaFormValues,
} from "../components/SchemaInputForm";
import { L } from "../lib/i18n";
import {
  addCustomTemplate,
  type DefaultEditorMode,
  getCustomTemplates,
  getDefaultEditorMode,
  getShowTestRunnerByDefault,
  upsertQuickRunPreset,
} from "../lib/preferences";
import { pickDefaultReadyModel } from "../lib/workflowSerializer";
import {
  applyTemplateName,
  buildWorkflowTemplate,
  upsertModelInFrontmatter,
  type WorkflowTemplateId,
} from "../lib/workflowTemplates";
import {
  createWorkflow,
  getActiveWorkspaceId,
  getActorGroups,
  getConnections,
  getDefaultModel,
  getModels,
  getSecrets,
  getSelectedWorkflowName,
  getTools,
  getWorkflowDetail,
  getWorkflowDraft,
  getWorkflowLiveDetail,
  getWorkflowPaneTab,
  isWorkflowEditorOpen,
  openWorkflow,
  openWorkflowEditor,
  refreshWorkspaceTests,
  runWorkflowTests,
  saveWorkflow,
  setWorkflowDraft,
  startWorkflowRun,
  validateWorkflowDraft,
} from "../store/appStore";
import { pushToast } from "../ui";
import { WorkflowDialogs } from "./workflows/WorkflowDialogs";
import { WorkflowDirectoryView } from "./workflows/WorkflowDirectoryView";
import { WorkflowEditorView } from "./workflows/WorkflowEditorView";

export function WorkflowsPage() {
  const viewMode = signal<DefaultEditorMode>(getDefaultEditorMode());
  const showTestRunner = signal<boolean>(getShowTestRunnerByDefault());

  const inputMode = signal<"form" | "json">("form");
  const formFields = signal<Record<string, string>>({});
  const rawJson = signal("{}");
  const sessionId = signal("");
  const advancedOpen = signal(false);
  const saving = signal(false);
  const running = signal(false);

  // Track persisted disk Markdown independently so debounced validation never wipes `unsaved` state
  const savedMarkdown = signal<string>("");
  let capturedWorkflowKey = "";
  let hydratedInputKey = "";

  // New Workflow Modal state
  const createModalOpen = signal(false);
  const newWorkflowName = signal("");
  const newWorkflowModel = signal<string>("mock-smart");
  const newWorkflowTemplate = signal<WorkflowTemplateId>("simple");
  const selectedCustomTemplateId = signal<string | null>(null);
  const wizardSqlConnections = signal<string[]>([]);
  const wizardTablesByConn = signal<Record<string, string[]>>({});
  const wizardKnowledgeConnections = signal<string[]>([]);

  // Save as Custom Template Modal state
  const templateModalOpen = signal(false);
  const templateName = signal("");
  const templateDesc = signal("");
  const templateMarkdown = signal("");

  // Save as Quick-Run Preset Modal state
  const presetModalOpen = signal(false);
  const presetTitle = signal("");
  const presetPinned = signal(true);

  let validateTimer: ReturnType<typeof setTimeout> | null = null;
  let saveTestTimer: ReturnType<typeof setTimeout> | null = null;

  effect(() => {
    viewMode.set(getDefaultEditorMode());
  });
  effect(() => {
    showTestRunner.set(getShowTestRunnerByDefault());
  });
  effect(() => {
    if ((getWorkflowPaneTab() === "tests" || getWorkflowPaneTab() === "chat") && !showTestRunner()) {
      showTestRunner.set(true);
    }
  });

  // Capture saved baseline when opening or switching workflows (never overwritten by validation)
  effect(() => {
    const open = isWorkflowEditorOpen();
    const wsId = getActiveWorkspaceId();
    const selName = getSelectedWorkflowName();
    const det = getWorkflowDetail();
    if (!open || !selName) {
      capturedWorkflowKey = "";
      return;
    }
    const key = `${wsId}:${selName}`;
    if (det && det.name === selName && capturedWorkflowKey !== key) {
      capturedWorkflowKey = key;
      savedMarkdown.set(det.raw_markdown);
    }
  });

  // Hydrate Test Runner form inputs only when switching workflow or when new fields appear
  effect(() => {
    const det = getWorkflowDetail();
    if (!det) return;
    const key = `${getActiveWorkspaceId()}:${det.name}`;
    const defaults = initSchemaFormValues(det.inputs);
    if (hydratedInputKey !== key) {
      hydratedInputKey = key;
      formFields.set(defaults);
      rawJson.set(JSON.stringify(buildPayloadFromSchemaValues(det.inputs, defaults), null, 2));
      advancedOpen.set(false);
      return;
    }
    const current = formFields();
    let changed = false;
    const merged: Record<string, string> = { ...current };
    for (const f of det.inputs) {
      if (!(f.name in merged)) {
        merged[f.name] = defaults[f.name];
        changed = true;
      }
    }
    if (changed) {
      formFields.set(merged);
    }
  });

  const isDirty = () => {
    if (!isWorkflowEditorOpen() || !getSelectedWorkflowName()) return false;
    return getWorkflowDraft() !== savedMarkdown();
  };

  const handleDraftChange = (nextText: string) => {
    setWorkflowDraft(nextText);
    if (validateTimer) clearTimeout(validateTimer);
    validateTimer = setTimeout(() => {
      void validateWorkflowDraft(nextText, getSelectedWorkflowName() ?? undefined);
    }, 260);
  };

  cleanup(() => {
    if (validateTimer) clearTimeout(validateTimer);
    if (saveTestTimer) clearTimeout(saveTestTimer);
  });

  const runDirectAndCallerTests = async (wfName: string, wsId: string) => {
    try {
      const summary = await runWorkflowTests({
        workspaceId: wsId,
        workflow: wfName,
        includeCallers: true,
      });
      if (summary.failed > 0) {
        pushToast({
          title: L(
            `${summary.failed} test case(s) failed`,
            `${summary.failed} 个测试用例失败`,
          ),
          description: L(
            `Targets: ${summary.targets.join(", ")}`,
            `检测范围：${summary.targets.join(", ")}`,
          ),
          tone: "warning",
        });
      }
    } catch {
      // Ignore if test suite cannot run yet
    }
  };

  const handleSave = async () => {
    const name = getSelectedWorkflowName();
    if (!name || saving()) return;
    if (saveTestTimer) {
      clearTimeout(saveTestTimer);
      saveTestTimer = null;
    }
    saving.set(true);
    try {
      const wsId = getActiveWorkspaceId();
      const saved = await saveWorkflow(name, getWorkflowDraft());
      savedMarkdown.set(saved.raw_markdown);
      void refreshWorkspaceTests(wsId);
      const targetWf = saved.parsed?.name || saved.name || name;
      saveTestTimer = setTimeout(() => {
        saveTestTimer = null;
        void runDirectAndCallerTests(targetWf, wsId);
      }, 1000);
    } catch (err) {
      pushToast({
        title: L("Failed to save workflow", "保存工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      saving.set(false);
    }
  };

  const buildCurrentTestPayload = (): Record<string, unknown> | null => {
    const det = getWorkflowDetail();
    if (inputMode() === "json") {
      try {
        const parsed = JSON.parse(rawJson());
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          throw new Error(L("Input JSON must be an object", "输入 JSON 必须是对象"));
        }
        return parsed as Record<string, unknown>;
      } catch (err) {
        pushToast({
          title: L("Invalid JSON input", "输入 JSON 格式无效"),
          description: err instanceof Error ? err.message : String(err),
          tone: "danger",
        });
        return null;
      }
    }
    return buildPayloadFromSchemaValues(det?.inputs ?? [], formFields());
  };

  const handleRun = async () => {
    const name = getSelectedWorkflowName();
    if (!name || running()) return;
    if (!showTestRunner()) {
      showTestRunner.set(true);
    }
    if (isDirty()) {
      await handleSave();
    }
    const payload = buildCurrentTestPayload();
    if (!payload) return;

    running.set(true);
    try {
      await startWorkflowRun({
        workspaceId: getActiveWorkspaceId(),
        workflowName: name,
        input: payload,
        sessionId: sessionId().trim() || undefined,
        source: "studio",
        switchToSessions: false,
      });
    } catch (err) {
      pushToast({
        title: L("Failed to run workflow", "启动工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      running.set(false);
    }
  };

  const resetDataQaWizardDefaults = () => {
    const conns = getConnections();
    const sqlConns = conns.filter((c) => c.kind === "sql");
    const kbConns = conns.filter((c) => c.kind === "knowledge");
    const nextTables: Record<string, string[]> = {};
    const defaultSqlNames: string[] = [];
    for (const c of sqlConns) {
      const tableNames = Object.keys(c.adhoc?.tables ?? {}).sort();
      nextTables[c.name] = tableNames;
      if (c.adhoc?.enabled || sqlConns.length === 1) {
        defaultSqlNames.push(c.name);
      }
    }
    wizardSqlConnections.set(defaultSqlNames);
    wizardTablesByConn.set(nextTables);
    wizardKnowledgeConnections.set(kbConns.map((c) => c.name));
  };

  const toggleWizardSqlConnection = (connName: string, checked: boolean) => {
    wizardSqlConnections.update((prev) =>
      checked
        ? prev.includes(connName)
          ? prev
          : [...prev, connName]
        : prev.filter((c) => c !== connName),
    );
    if (checked && !wizardTablesByConn()[connName]) {
      const conn = getConnections().find((c) => c.name === connName);
      const tableNames = Object.keys(conn?.adhoc?.tables ?? {}).sort();
      wizardTablesByConn.update((prev) => ({ ...prev, [connName]: tableNames }));
    }
  };

  const toggleWizardSqlTable = (connName: string, tableName: string, checked: boolean) => {
    wizardTablesByConn.update((prev) => {
      const curr = prev[connName] ?? [];
      const next = checked
        ? curr.includes(tableName)
          ? curr
          : [...curr, tableName]
        : curr.filter((t) => t !== tableName);
      return { ...prev, [connName]: next };
    });
  };

  const toggleWizardKnowledgeConnection = (connName: string, checked: boolean) => {
    wizardKnowledgeConnections.update((prev) =>
      checked
        ? prev.includes(connName)
          ? prev
          : [...prev, connName]
        : prev.filter((c) => c !== connName),
    );
  };

  const openNewWorkflowModal = () => {
    newWorkflowName.set("");
    newWorkflowModel.set(getDefaultModel() || pickDefaultReadyModel(getModels(), getSecrets()));
    newWorkflowTemplate.set("simple");
    selectedCustomTemplateId.set(null);
    resetDataQaWizardDefaults();
    createModalOpen.set(true);
  };

  const handleCreate = async () => {
    const name = newWorkflowName().trim();
    if (!name) return;
    try {
      const chosenModel = newWorkflowModel() || pickDefaultReadyModel(getModels(), getSecrets());
      const customId = selectedCustomTemplateId();
      const tpl = customId ? getCustomTemplates().find((t) => t.id === customId) : undefined;
      const actorGroups = Object.keys(getActorGroups() ?? {});
      const sqlSelections = wizardSqlConnections().map((connName) => ({
        connection: connName,
        tables: wizardTablesByConn()[connName] ?? [],
      }));
      const content = tpl
        ? upsertModelInFrontmatter(applyTemplateName(tpl.markdown, name), chosenModel)
        : buildWorkflowTemplate({
            name,
            template: newWorkflowTemplate(),
            defaultModel: chosenModel,
            firstTool: getTools()[0] ?? null,
            dataQa: {
              sqlSelections,
              knowledgeConnections: wizardKnowledgeConnections(),
              actorGroups,
            },
          });
      await createWorkflow(name, content);
      newWorkflowName.set("");
      newWorkflowTemplate.set("simple");
      selectedCustomTemplateId.set(null);
      resetDataQaWizardDefaults();
      createModalOpen.set(false);
      capturedWorkflowKey = "";
      await openWorkflowEditor(name);
    } catch (err) {
      pushToast({
        title: L("Failed to create workflow", "创建工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    }
  };

  const openSaveTemplateDialog = async (source: {
    name: string;
    description?: string | null;
    markdown?: string;
  }) => {
    let md = source.markdown;
    if (!md) {
      await openWorkflow(source.name);
      md = getWorkflowDetail()?.raw_markdown ?? "";
    }
    templateName.set(source.name);
    templateDesc.set(source.description ?? "");
    templateMarkdown.set(md);
    templateModalOpen.set(true);
  };

  const handleSaveCustomTemplate = () => {
    const name = templateName().trim();
    const md = templateMarkdown();
    if (!name || !md.trim()) return;
    addCustomTemplate({
      name,
      description: templateDesc().trim(),
      markdown: md,
    });
    templateModalOpen.set(false);
    pushToast({
      title: L(`Saved template "${name}"`, `已保存自定义模板「${name}」`),
      tone: "success",
    });
  };

  const openSavePresetDialog = () => {
    const wfName = getSelectedWorkflowName();
    if (!wfName) return;
    const payload = buildCurrentTestPayload();
    if (!payload) return;
    presetTitle.set(wfName);
    presetPinned.set(true);
    presetModalOpen.set(true);
  };

  const handleSavePreset = () => {
    const wfName = getSelectedWorkflowName();
    const title = presetTitle().trim();
    if (!wfName || !title) return;
    const payload = buildCurrentTestPayload();
    if (!payload) return;
    upsertQuickRunPreset({
      title,
      workflow: wfName,
      input: payload,
      pinned: presetPinned(),
    });
    presetModalOpen.set(false);
    pushToast({
      title: L(`Saved preset "${title}"`, `已保存快捷运行「${title}」`),
      description: presetPinned()
        ? L("Pinned to the Sidebar for 1-click launch.", "已固定到侧栏，可一键触发运行。")
        : undefined,
      tone: "success",
    });
  };

  const applySnippetToDraft = (nextMarkdown: string) => {
    setWorkflowDraft(nextMarkdown);
    void validateWorkflowDraft(nextMarkdown, getSelectedWorkflowName() ?? undefined);
  };

  keymap.bind({
    "mod+s": () => {
      if (isWorkflowEditorOpen()) void handleSave();
    },
    "mod+enter": () => {
      if (isWorkflowEditorOpen()) void handleRun();
    },
  });

  const liveDetail = () => {
    const d = getWorkflowLiveDetail();
    const det = getWorkflowDetail();
    if (!d || !det) return null;
    const wfName = det.name;
    const parsedName = det.parsed?.name?.trim();
    return d.run.workflow_name === wfName ||
      (Boolean(parsedName) && d.run.workflow_name === parsedName)
      ? d
      : null;
  };

  return (
    <View style={{ flex: 1 }}>
      <If
        when={isWorkflowEditorOpen()}
        else={
          <WorkflowDirectoryView
            onOpenNewWorkflow={openNewWorkflowModal}
            onOpenSaveTemplate={openSaveTemplateDialog}
          />
        }
      >
        <WorkflowEditorView
          viewMode={viewMode()}
          onChangeViewMode={(m) => viewMode.set(m)}
          showTestRunner={showTestRunner()}
          onToggleTestRunner={() => showTestRunner.update((v) => !v)}
          isDirty={isDirty()}
          saving={saving()}
          onSave={() => void handleSave()}
          onDraftChange={handleDraftChange}
          onApplySnippet={applySnippetToDraft}
          onOpenSaveTemplate={(src) => void openSaveTemplateDialog(src)}
          inputMode={inputMode()}
          onChangeInputMode={(m) => inputMode.set(m)}
          formFields={formFields()}
          onChangeFormFields={(next) => formFields.set(next)}
          rawJson={rawJson()}
          onChangeRawJson={(val) => rawJson.set(val)}
          sessionId={sessionId()}
          onChangeSessionId={(val) => sessionId.set(val)}
          advancedOpen={advancedOpen()}
          onToggleAdvanced={() => advancedOpen.update((v) => !v)}
          running={running()}
          liveDetail={liveDetail()}
          onRun={() => void handleRun()}
          onOpenSavePreset={openSavePresetDialog}
          onRunTests={(wf, ws) => void runDirectAndCallerTests(wf, ws)}
        />
      </If>

      <WorkflowDialogs
        createModalOpen={createModalOpen()}
        onCreateOpenChange={(open) => createModalOpen.set(open)}
        newWorkflowName={newWorkflowName()}
        onChangeNewWorkflowName={(val) => newWorkflowName.set(val)}
        newWorkflowModel={newWorkflowModel()}
        onChangeNewWorkflowModel={(val) => newWorkflowModel.set(val)}
        newWorkflowTemplate={newWorkflowTemplate()}
        onChangeNewWorkflowTemplate={(val) => newWorkflowTemplate.set(val)}
        selectedCustomTemplateId={selectedCustomTemplateId()}
        onChangeSelectedCustomTemplateId={(id) => selectedCustomTemplateId.set(id)}
        wizardSqlConnections={wizardSqlConnections()}
        wizardTablesByConn={wizardTablesByConn()}
        wizardKnowledgeConnections={wizardKnowledgeConnections()}
        onToggleWizardSqlConnection={toggleWizardSqlConnection}
        onToggleWizardSqlTable={toggleWizardSqlTable}
        onToggleWizardKnowledgeConnection={toggleWizardKnowledgeConnection}
        onCreateWorkflow={() => void handleCreate()}
        templateModalOpen={templateModalOpen()}
        onTemplateOpenChange={(open) => templateModalOpen.set(open)}
        templateName={templateName()}
        onChangeTemplateName={(val) => templateName.set(val)}
        templateDesc={templateDesc()}
        onChangeTemplateDesc={(val) => templateDesc.set(val)}
        onSaveCustomTemplate={handleSaveCustomTemplate}
        presetModalOpen={presetModalOpen()}
        onPresetOpenChange={(open) => presetModalOpen.set(open)}
        presetTitle={presetTitle()}
        onChangePresetTitle={(val) => presetTitle.set(val)}
        presetPinned={presetPinned()}
        onChangePresetPinned={(val) => presetPinned.set(val)}
        onSavePreset={handleSavePreset}
      />
    </View>
  );
}
