import { cleanup, effect, keymap, signal, untracked, View } from "nsh";
import {
  buildPayloadFromSchemaValues,
  initSchemaFormValues,
  reconcileSchemaFormValues,
} from "../components/SchemaInputForm";
import type { ConfigureTarget } from "../components/workflow-builder/inspector/WorkflowConfigurePanel";
import { L } from "../lib/i18n";
import {
  addCustomTemplate,
  getCustomTemplates,
  getDefaultEditorMode,
  upsertQuickRunPreset,
} from "../lib/preferences";
import { isChatModel, pickDefaultReadyModel } from "../lib/modelReadiness";
import {
  createWorkflow,
  deriveWorkflowSlug,
  editWorkflow,
  pickPreferredStarterTool,
  type WorkflowTemplateId,
} from "../lib/workflowDocument";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { WorkflowDetail } from "../store/types";
import { APP_ACTIONS, pushToast } from "../ui";
import {
  type DataGoalMode,
  NewWorkflowChooserView,
  type ScheduleTargetMode,
  type TriggerPresetMode,
  type WorkflowGoalId,
} from "./workflows/NewWorkflowChooserView";
import { WorkflowDialogs } from "./workflows/WorkflowDialogs";
import { WorkflowDirectoryView } from "./workflows/WorkflowDirectoryView";
import {
  type DebugSubMode,
  type EditorPanelMode,
  type EditorTopTab,
  type EditorViewMode,
  WorkflowEditorView,
} from "./workflows/WorkflowEditorView";

function toEditorViewMode(mode: ReturnType<typeof getDefaultEditorMode>): EditorViewMode {
  return mode === "editor" ? "editor" : "visual";
}

export function WorkflowsPage() {
  const store = useWorkbenchStore();
  const editorLocal = store.workflows.editorLocal;
  const topTab = editorLocal.topTab;
  const viewMode = (): EditorViewMode =>
    editorLocal.viewMode() ?? toEditorViewMode(getDefaultEditorMode());
  const setViewMode = (mode: EditorViewMode) => {
    editorLocal.viewMode.set(mode);
  };
  const panelMode = editorLocal.panelMode;
  const debugSubMode = editorLocal.debugSubMode;
  const selectedTarget = editorLocal.selectedTarget;
  const debugStepInspectActive = signal(
    untracked(() => panelMode() === "debug" && selectedTarget().kind === "step"),
  );

  const highlightedTestCase = signal<string | null>(null);
  const highlightedEvalCase = signal<string | null>(null);

  const inputMode = editorLocal.inputMode;
  const formFields = editorLocal.formFields;
  const rawJson = editorLocal.rawJson;
  const saving = signal(false);
  const running = signal(false);

  // Track persisted disk Markdown independently so debounced validation never wipes `unsaved` state
  const savedMarkdown = editorLocal.savedMarkdown;
  let lastSchemaDefaults: Record<string, string> = {};
  let lastSchemaRawJson = "";
  let initialSchemaBoot = false;
  let trackedSuiteWorkflowKey = "";
  let knownTestNames = new Set<string>();
  let knownEvalIds = new Set<string>();
  let wasEditorOpen = untracked(() => store.workflows.isEditorOpen());

  // Goal-Based New Workflow Chooser state
  const chooserGoal = signal<WorkflowGoalId>("answer");
  const chooserTitle = signal("");
  const chooserDataMode = signal<DataGoalMode>("data_qa_assistant");
  const chooserModel = signal<string>("");
  const chooserScheduleExpr = signal("every 5m");
  const chooserScheduleTarget = signal<ScheduleTargetMode>("bash");
  const chooserScheduleBashCmd = signal('echo "Scheduled run completed"');
  const chooserScheduleTsCode = signal(
    'export default async function run() {\n  return { ok: true, at: new Date().toISOString() };\n}\n',
  );
  const chooserScheduleToolName = signal<string | null>(null);
  const chooserTriggerPreset = signal<TriggerPresetMode>("webhook");
  const chooserTriggerPaths = signal("inbox/*.md");
  const selectedCustomTemplateId = signal<string | null>(null);
  const wizardSqlConnections = signal<string[]>([]);
  const wizardTablesByConn = signal<Record<string, string[]>>({});
  const wizardKnowledgeConnections = signal<string[]>([]);
  const creatingWorkflow = signal(false);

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

  let lastDefaultEditorMode = untracked(getDefaultEditorMode);
  effect(() => {
    const nextDefault = getDefaultEditorMode();
    if (nextDefault !== lastDefaultEditorMode) {
      lastDefaultEditorMode = nextDefault;
      editorLocal.viewMode.set(null);
    }
  });

  // Reset transient tab state when closing editor, and close chooser when opening any editor
  effect(() => {
    const open = store.workflows.isEditorOpen();
    if (open) {
      store.workflows.setChooserOpen(false);
    }
    if (wasEditorOpen && !open) {
      topTab.set("flow");
      panelMode.set("configure");
      store.workflows.setPaneTab("run");
      debugStepInspectActive.set(false);
    }
    wasEditorOpen = open;
  });

  // React to external jumps via setWorkflowPaneTab (e.g. Sessions -> Tests, Chat "Open Evals" -> Evals)
  effect(() => {
    const paneTab = store.workflows.paneTab();
    if (paneTab === "tests") {
      topTab.set("tests");
      void store.quality.refreshWorkspaceTests(store.workspaces.activeWorkspaceId());
    } else if (paneTab === "evals") {
      topTab.set("evals");
      const wsId = store.workspaces.activeWorkspaceId();
      const wfName =
        untracked(() => store.workflows.selectedWorkflow()?.parsed?.name || store.workflows.selectedWorkflowName() || "");
      void store.quality.refreshWorkspaceEvals(wsId);
      if (wfName) void store.quality.refreshEvalResults(wfName, 20, wsId);
    } else if (paneTab === "chat") {
      topTab.set("flow");
      panelMode.set("debug");
      debugSubMode.set("chat");
      debugStepInspectActive.set(false);
    }
  });

  // Capture saved baseline when opening or switching workflows (never overwritten by validation)
  effect(() => {
    const open = store.workflows.isEditorOpen();
    const wsId = store.workspaces.activeWorkspaceId();
    const selName = store.workflows.selectedWorkflowName();
    const det = store.workflows.selectedWorkflow();
    if (!open || !selName) {
      editorLocal.capturedKey.set("");
      return;
    }
    const key = `${wsId}:${selName}`;
    const prevKey = untracked(() => editorLocal.capturedKey());
    if (det && det.name === selName) {
      if (prevKey !== key) {
        editorLocal.capturedKey.set(key);
        savedMarkdown.set(det.raw_markdown);
        selectedTarget.set({ kind: "workflow" });
        debugStepInspectActive.set(false);
        highlightedTestCase.set(null);
        highlightedEvalCase.set(null);
      } else if (!untracked(() => savedMarkdown())) {
        savedMarkdown.set(det.raw_markdown);
      }
    }
  });

  // Track newly added test/eval cases (e.g., from Debug Chat save actions) to highlight & navigate
  effect(() => {
    const open = store.workflows.isEditorOpen();
    const wsId = store.workspaces.activeWorkspaceId();
    const selName = store.workflows.selectedWorkflowName();
    const det = store.workflows.selectedWorkflow();
    const canonical = det?.parsed?.name || selName || "";
    const stem = det?.file_name?.replace(/\.md$/, "");

    const testSuite = store.quality.testSuites().find(
      (s) =>
        (canonical && s.workflow === canonical) ||
        (selName && s.workflow === selName) ||
        (stem && s.file_name === `${stem}.test.yaml`),
    );
    const evalSuite = store.quality.evalSuites().find(
      (s) =>
        (canonical && s.workflow === canonical) ||
        (selName && s.workflow === selName) ||
        (stem && s.file_name === `${stem}.eval.yaml`),
    );

    const curTests = new Set((testSuite?.cases ?? []).map((c) => c.name));
    const curEvals = new Set((evalSuite?.cases ?? []).map((c) => c.id));

    if (!open || !selName) {
      trackedSuiteWorkflowKey = "";
      knownTestNames = new Set();
      knownEvalIds = new Set();
      return;
    }

    const key = `${wsId}:${selName}`;
    if (trackedSuiteWorkflowKey !== key) {
      trackedSuiteWorkflowKey = key;
      knownTestNames = curTests;
      knownEvalIds = curEvals;
      return;
    }

    const addedTest = [...curTests].find((n) => !knownTestNames.has(n)) ?? null;
    const addedEval = [...curEvals].find((id) => !knownEvalIds.has(id)) ?? null;
    knownTestNames = curTests;
    knownEvalIds = curEvals;

    const inDebugChat = untracked(
      () => topTab() === "flow" && panelMode() === "debug" && debugSubMode() === "chat",
    );
    if (inDebugChat && addedTest) {
      highlightedTestCase.set(addedTest);
      topTab.set("tests");
      store.workflows.setPaneTab("tests");
    } else if (inDebugChat && addedEval) {
      highlightedEvalCase.set(addedEval);
      topTab.set("evals");
      store.workflows.setPaneTab("evals");
    } else if (addedEval && untracked(() => topTab() === "evals")) {
      highlightedEvalCase.set(addedEval);
    }
  });

  const syncRunnerInputsFromDetail = (det: WorkflowDetail) => {
    const defaults = initSchemaFormValues(det.inputs);
    const defaultRawJson = JSON.stringify(
      buildPayloadFromSchemaValues(det.inputs, defaults),
      null,
      2,
    );
    if (det.inputs.length === 0 && det.diagnostics.some((d) => d.severity === "error")) {
      return;
    }
    const current = untracked(() => formFields());
    const { values: merged, changed } = reconcileSchemaFormValues(
      current,
      lastSchemaDefaults,
      defaults,
      det.inputs,
    );
    const prevRawJson = lastSchemaRawJson;
    lastSchemaDefaults = defaults;
    lastSchemaRawJson = defaultRawJson;
    if (changed) {
      formFields.set(merged);
      if (untracked(() => rawJson()) === prevRawJson) {
        rawJson.set(JSON.stringify(buildPayloadFromSchemaValues(det.inputs, merged), null, 2));
      }
    }
  };

  effect(() => {
    const open = store.workflows.isEditorOpen();
    const wsId = store.workspaces.activeWorkspaceId();
    const det = store.workflows.selectedWorkflow();
    const selName = store.workflows.selectedWorkflowName();
    if (!open || !det || !selName || det.name !== selName) {
      if (!open) {
        editorLocal.hydratedInputKey.set("");
        lastSchemaDefaults = {};
        lastSchemaRawJson = "";
        initialSchemaBoot = false;
      }
      return;
    }
    const key = `${wsId}:${det.name}`;
    const prevHydrated = untracked(() => editorLocal.hydratedInputKey());
    if (prevHydrated !== key) {
      editorLocal.hydratedInputKey.set(key);
      initialSchemaBoot = true;
      const defaults = initSchemaFormValues(det.inputs ?? []);
      lastSchemaDefaults = defaults;
      const defaultRaw = JSON.stringify(
        buildPayloadFromSchemaValues(det.inputs ?? [], defaults),
        null,
        2,
      );
      lastSchemaRawJson = defaultRaw;
      formFields.set(defaults);
      rawJson.set(defaultRaw);
      return;
    }
    if (!initialSchemaBoot) {
      initialSchemaBoot = true;
      const defaults = initSchemaFormValues(det.inputs ?? []);
      lastSchemaDefaults = defaults;
      lastSchemaRawJson = JSON.stringify(
        buildPayloadFromSchemaValues(det.inputs ?? [], defaults),
        null,
        2,
      );
    }
    syncRunnerInputsFromDetail(det);
  });

  const isDirty = () => {
    const det = store.workflows.selectedWorkflow();
    if (!det) return false;
    return store.workflows.draft() !== savedMarkdown();
  };

  const handleDraftChange = (nextText: string) => {
    store.workflows.setDraft(nextText);
    if (validateTimer) clearTimeout(validateTimer);
    validateTimer = setTimeout(() => {
      validateTimer = null;
      void store.workflows.validateDraft(nextText, store.workflows.selectedWorkflowName() ?? undefined);
    }, 350);
  };

  cleanup(() => {
    if (validateTimer) {
      clearTimeout(validateTimer);
      validateTimer = null;
      const draft = untracked(store.workflows.draft);
      const wfName = untracked(store.workflows.selectedWorkflowName) ?? undefined;
      if (draft) {
        void store.workflows.validateDraft(draft, wfName);
      }
    }
    if (saveTestTimer) clearTimeout(saveTestTimer);
  });

  const runDirectAndCallerTests = async (wfName: string, wsId: string) => {
    try {
      const summary = await store.quality.runWorkflowTests(
        { workflow: wfName, includeCallers: true },
        wsId,
      );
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
    const name = store.workflows.selectedWorkflowName();
    if (!name || saving()) return;
    if (saveTestTimer) {
      clearTimeout(saveTestTimer);
      saveTestTimer = null;
    }
    saving.set(true);
    try {
      const wsId = store.workspaces.activeWorkspaceId();
      const saved = await store.workflows.save(name, store.workflows.draft(), wsId);
      savedMarkdown.set(saved.raw_markdown);
      syncRunnerInputsFromDetail(saved);
      void store.quality.refreshWorkspaceTests(wsId);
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
    const det = store.workflows.selectedWorkflow();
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
    const name = store.workflows.selectedWorkflowName();
    const hasErrors = (store.workflows.selectedWorkflow()?.diagnostics ?? []).some(
      (d) => d.severity === "error",
    );
    if (!name || running() || hasErrors) return;

    topTab.set("flow");
    panelMode.set("debug");
    debugSubMode.set("single");
    debugStepInspectActive.set(false);
    store.workflows.setPaneTab("run");

    if (isDirty()) {
      await handleSave();
    }
    const payload = buildCurrentTestPayload();
    if (!payload) return;

    running.set(true);
    try {
      await store.runs.startRun({
        workspaceId: store.workspaces.activeWorkspaceId(),
        workflowName: name,
        input: payload,
        source: "studio",
        origin: "debug",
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
    const conns = store.catalog.connections();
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
      const conn = store.catalog.connections().find((c) => c.name === connName);
      const tableNames = Object.keys(conn?.adhoc?.tables ?? {}).sort();
      wizardTablesByConn.update((prev) => ({ ...prev, [connName]: tableNames }));
    }
  };

  const toggleWizardSqlTable = (connName: string, tableName: string, checked: boolean) => {
    const cur = wizardTablesByConn()[connName] ?? [];
    const next = checked
      ? cur.includes(tableName)
        ? cur
        : [...cur, tableName]
      : cur.filter((t) => t !== tableName);
    wizardTablesByConn.update((prev) => ({ ...prev, [connName]: next }));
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

  const resolveWorkspaceDefaultChatModel = (): string | null => {
    const dm = store.catalog.defaultModel()?.trim();
    if (!dm) return null;
    const models = store.catalog.models();
    if (models.length === 0) return dm;
    const found = models.find((m) => m.name === dm);
    return found && isChatModel(found) ? dm : null;
  };

  const openNewWorkflowChooser = (initialGoal: WorkflowGoalId = "answer") => {
    const chatModels = store.catalog.models().filter(isChatModel);
    const preferredFallback =
      pickDefaultReadyModel(chatModels, store.catalog.secrets()) || chatModels[0]?.name || "";
    const tools = store.catalog.tools();
    chooserGoal.set(initialGoal);
    chooserTitle.set("");
    chooserDataMode.set("data_qa_assistant");
    chooserModel.set(resolveWorkspaceDefaultChatModel() ?? preferredFallback);
    chooserScheduleExpr.set("every 5m");
    chooserScheduleTarget.set("bash");
    chooserScheduleBashCmd.set('echo "Scheduled run completed"');
    chooserScheduleTsCode.set(
      'export default async function run() {\n  return { ok: true, at: new Date().toISOString() };\n}\n',
    );
    chooserScheduleToolName.set(tools[0]?.name ?? null);
    chooserTriggerPreset.set("webhook");
    chooserTriggerPaths.set("inbox/*.md");
    selectedCustomTemplateId.set(null);
    resetDataQaWizardDefaults();
    store.workflows.setChooserOpen(true);
  };

  const handleCreateFromChooser = async () => {
    if (creatingWorkflow()) return;
    const title = chooserTitle().trim();
    if (!title) return;

    creatingWorkflow.set(true);
    try {
      const existingNames = store.workflows.items().map((w) => w.name);
      const slug = deriveWorkflowSlug(title, existingNames);
      const wsDefault = resolveWorkspaceDefaultChatModel();
      const selectedModel = chooserModel().trim();
      const effectiveModel = wsDefault ? undefined : selectedModel || undefined;
      const goal = chooserGoal();

      let content = "";

      if (goal === "templates") {
        const customId = selectedCustomTemplateId();
        const customTpl = customId
          ? getCustomTemplates().find((t) => t.id === customId) ?? null
          : null;
        if (!customTpl) {
          pushToast({
            title: L("Select a saved template first", "请先选择一个已保存模板"),
            tone: "warning",
          });
          return;
        }
        const validated = await store.workflows
          .validateDraft(customTpl.markdown, slug, undefined, { updateActiveState: false })
          .catch(() => null);
        content = editWorkflow(
          { kind: "draft", rawMarkdown: customTpl.markdown, parsed: validated?.parsed ?? null },
          {
            kind: "set_identity",
            name: slug,
            title,
            ...(effectiveModel ? { model: effectiveModel } : {}),
          },
        ).markdown;
      } else if (goal === "schedule") {
        const schedExpr = chooserScheduleExpr().trim() || "every 5m";
        const target = chooserScheduleTarget();
        const existingToolNames = new Set(store.catalog.tools().map((t) => t.name));
        let scriptToolName = slug;
        if (existingToolNames.has(scriptToolName)) {
          let i = 2;
          while (existingToolNames.has(`${slug}_script_${i}`)) i += 1;
          scriptToolName = `${slug}_script_${i}`;
        }

        let stepToolName = scriptToolName;
        if (target === "bash") {
          const cmd = chooserScheduleBashCmd().trim();
          if (!cmd) return;
          await store.catalog.upsertTool({
            name: scriptToolName,
            display_name: title,
            type: "bash",
            description: title,
            command: "/bin/sh",
            args: ["-c", cmd],
            timeout_ms: 60000,
            max_output_chars: 16000,
            require_approval: false,
            source_file: "config/tools/scheduled-scripts.yaml",
          });
        } else if (target === "ts") {
          const code = chooserScheduleTsCode().trim();
          if (!code) return;
          await store.catalog.upsertTool({
            name: scriptToolName,
            display_name: title,
            type: "ts",
            description: title,
            runtime: "sandbox",
            code: chooserScheduleTsCode(),
            timeout_ms: 60000,
            max_output_chars: 16000,
            require_approval: false,
            source_file: "config/tools/scheduled-scripts.yaml",
          });
        } else {
          const pickedTool = chooserScheduleToolName()?.trim();
          if (!pickedTool) return;
          stepToolName = pickedTool;
        }

        content = createWorkflow({
          kind: "template",
          name: slug,
          title,
          template: "scheduled_script",
          schedule: {
            expression: schedExpr,
            toolName: stepToolName,
          },
        }).markdown;
      } else {
        let template: WorkflowTemplateId = "simple";
        if (goal === "answer") {
          template = "simple";
        } else if (goal === "data") {
          template =
            chooserDataMode() === "data_qa_assistant"
              ? "data_qa_assistant"
              : "tool_pipeline";
        } else if (goal === "investigate") {
          template = "investigate";
        } else if (goal === "trigger") {
          template = "event_trigger";
        } else if (goal === "blank") {
          template = "blank";
        }

        const sqlSelections = wizardSqlConnections().map((connName) => ({
          connection: connName,
          tables: wizardTablesByConn()[connName] ?? [],
        }));
        const actorGroups = Object.keys(store.catalog.actorGroups() ?? {});
        const rawPaths = chooserTriggerPaths()
          .split(/[\n,]/)
          .map((p) => p.trim())
          .filter(Boolean);

        content = createWorkflow({
          kind: "template",
          name: slug,
          title,
          template,
          defaultModel: effectiveModel,
          firstTool: pickPreferredStarterTool(store.catalog.tools()),
          dataQa: {
            sqlSelections,
            knowledgeConnections: wizardKnowledgeConnections(),
            actorGroups,
          },
          trigger: {
            preset: chooserTriggerPreset(),
            paths: rawPaths.length > 0 ? rawPaths : ["inbox/*.md"],
          },
        }).markdown;
      }

      await store.workflows.create(slug, content);
      if (goal === "schedule") {
        await store.catalog.refreshSchedules();
      }
      chooserTitle.set("");
      chooserGoal.set("answer");
      selectedCustomTemplateId.set(null);
      resetDataQaWizardDefaults();
      store.workflows.setChooserOpen(false);
      editorLocal.capturedKey.set("");
      topTab.set("flow");
      setViewMode("visual");
      panelMode.set("debug");
      debugSubMode.set("single");
      selectedTarget.set({ kind: "workflow" });
      debugStepInspectActive.set(false);
      store.workflows.setPaneTab("run");
      if (store.workflows.selectedWorkflow()?.name !== slug) {
        await store.shell.openWorkflowEditor(slug);
      } else {
        store.shell.selectSection("workflows");
      }
    } catch (err) {
      pushToast({
        title: L("Failed to create workflow", "创建工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      creatingWorkflow.set(false);
    }
  };

  const openSaveTemplateDialog = async (source: {
    name: string;
    description?: string | null;
    markdown?: string;
  }) => {
    let md = source.markdown;
    if (!md) {
      await store.workflows.open(source.name);
      md = store.workflows.selectedWorkflow()?.raw_markdown ?? "";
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
    const wfName = store.workflows.selectedWorkflowName();
    if (!wfName) return;
    const payload = buildCurrentTestPayload();
    if (!payload) return;
    presetTitle.set(wfName);
    presetPinned.set(true);
    presetModalOpen.set(true);
  };

  const handleSavePreset = () => {
    const wfName = store.workflows.selectedWorkflowName();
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
    store.workflows.setDraft(nextMarkdown);
    void store.workflows.validateDraft(
      nextMarkdown,
      store.workflows.selectedWorkflowName() ?? undefined,
    );
  };

  keymap.onAction(APP_ACTIONS.saveWorkflow, () => {
    if (store.workflows.isEditorOpen()) void handleSave();
  });
  keymap.onAction(APP_ACTIONS.runWorkflow, () => {
    if (store.workflows.isEditorOpen()) void handleRun();
  });

  const liveDetail = () => {
    const d = store.runs.workflowLiveDetail();
    const det = store.workflows.selectedWorkflow();
    if (!d || !det) return null;
    const wfName = det.name;
    const parsedName = det.parsed?.name?.trim();
    return d.run.workflow_name === wfName ||
      (Boolean(parsedName) && d.run.workflow_name === parsedName)
      ? d
      : null;
  };

  const handleChangeTopTab = (next: EditorTopTab) => {
    topTab.set(next);
    if (next === "tests") {
      store.workflows.setPaneTab("tests");
      void store.quality.refreshWorkspaceTests(store.workspaces.activeWorkspaceId());
    } else if (next === "evals") {
      store.workflows.setPaneTab("evals");
      const wsId = store.workspaces.activeWorkspaceId();
      const wfName =
        store.workflows.selectedWorkflow()?.parsed?.name ||
        store.workflows.selectedWorkflowName() ||
        "";
      void store.quality.refreshWorkspaceEvals(wsId);
      if (wfName) void store.quality.refreshEvalResults(wfName, 20, wsId);
    } else {
      store.workflows.setPaneTab(
        panelMode() === "debug" && debugSubMode() === "chat" ? "chat" : "run",
      );
    }
  };

  const handleChangeViewMode = async (mode: EditorViewMode) => {
    if (mode === "visual" && viewMode() !== "visual") {
      if (validateTimer) {
        clearTimeout(validateTimer);
        validateTimer = null;
      }
      const draft = store.workflows.draft();
      const parsedRaw = store.workflows.selectedWorkflow()?.parsed?.raw_markdown ?? null;
      const norm = (s: string) => s.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
      if (draft && (parsedRaw === null || norm(parsedRaw) !== norm(draft))) {
        await store.workflows.validateDraft(
          draft,
          store.workflows.selectedWorkflowName() ?? undefined,
        );
      }
    }
    setViewMode(mode);
  };

  const handleChangePanelMode = (mode: EditorPanelMode) => {
    panelMode.set(mode);
    if (mode === "configure") {
      debugStepInspectActive.set(false);
      store.workflows.setPaneTab("run");
    } else {
      store.workflows.setPaneTab(debugSubMode() === "chat" ? "chat" : "run");
    }
  };

  const handleChangeDebugSubMode = (sub: DebugSubMode) => {
    debugSubMode.set(sub);
    store.workflows.setPaneTab(sub === "chat" ? "chat" : "run");
  };

  const handleSelectTarget = (target: ConfigureTarget) => {
    selectedTarget.set(target);
    if (panelMode() === "debug") {
      if (target.kind === "step") {
        debugStepInspectActive.set(true);
      } else if (target.kind === "start" || target.kind === "output") {
        debugStepInspectActive.set(false);
        panelMode.set("configure");
      } else {
        debugStepInspectActive.set(false);
      }
    }
  };

  const handleSavedTest = (caseName: string) => {
    knownTestNames.add(caseName);
    highlightedTestCase.set(caseName);
    topTab.set("tests");
    store.workflows.setPaneTab("tests");
    void store.quality.refreshWorkspaceTests(store.workspaces.activeWorkspaceId());
  };

  const handleSavedEval = (caseId: string) => {
    knownEvalIds.add(caseId);
    highlightedEvalCase.set(caseId);
    topTab.set("evals");
    store.workflows.setPaneTab("evals");
    const wsId = store.workspaces.activeWorkspaceId();
    const wfName =
      store.workflows.selectedWorkflow()?.parsed?.name ||
      store.workflows.selectedWorkflowName() ||
      "";
    void store.quality.refreshWorkspaceEvals(wsId);
    if (wfName) void store.quality.refreshEvalResults(wfName, 20, wsId);
  };

  return (
    <View style={{ flex: 1 }}>
      <If
        when={store.workflows.isEditorOpen()}
        else={
          <If
            when={store.workflows.chooserOpen()}
            else={
              <WorkflowDirectoryView
                onOpenNewWorkflow={() => openNewWorkflowChooser("answer")}
                onOpenSaveTemplate={openSaveTemplateDialog}
              />
            }
          >
            <NewWorkflowChooserView
              goal={chooserGoal()}
              onChangeGoal={(nextGoal) => chooserGoal.set(nextGoal)}
              title={chooserTitle()}
              onChangeTitle={(val) => chooserTitle.set(val)}
              dataMode={chooserDataMode()}
              onChangeDataMode={(mode) => chooserDataMode.set(mode)}
              wizardSqlConnections={wizardSqlConnections()}
              wizardTablesByConn={wizardTablesByConn()}
              wizardKnowledgeConnections={wizardKnowledgeConnections()}
              onToggleWizardSqlConnection={toggleWizardSqlConnection}
              onToggleWizardSqlTable={toggleWizardSqlTable}
              onToggleWizardKnowledgeConnection={toggleWizardKnowledgeConnection}
              scheduleExpression={chooserScheduleExpr()}
              onChangeScheduleExpression={(val) => chooserScheduleExpr.set(val)}
              scheduleTarget={chooserScheduleTarget()}
              onChangeScheduleTarget={(target) => chooserScheduleTarget.set(target)}
              scheduleBashCmd={chooserScheduleBashCmd()}
              onChangeScheduleBashCmd={(val) => chooserScheduleBashCmd.set(val)}
              scheduleTsCode={chooserScheduleTsCode()}
              onChangeScheduleTsCode={(val) => chooserScheduleTsCode.set(val)}
              scheduleToolName={chooserScheduleToolName()}
              onChangeScheduleToolName={(val) => chooserScheduleToolName.set(val)}
              triggerPreset={chooserTriggerPreset()}
              onChangeTriggerPreset={(preset) => chooserTriggerPreset.set(preset)}
              triggerPaths={chooserTriggerPaths()}
              onChangeTriggerPaths={(val) => chooserTriggerPaths.set(val)}
              selectedCustomTemplateId={selectedCustomTemplateId()}
              onChangeSelectedCustomTemplateId={(id) => selectedCustomTemplateId.set(id)}
              selectedModel={chooserModel()}
              onChangeSelectedModel={(val) => chooserModel.set(val)}
              onOpenModelSettings={() => {
                store.shell.setSettingsTab("models");
                store.shell.selectSection("settings");
              }}
              creating={creatingWorkflow()}
              onCancel={() => store.workflows.setChooserOpen(false)}
              onCreate={() => void handleCreateFromChooser()}
            />
          </If>
        }
      >
        <WorkflowEditorView
          topTab={topTab()}
          onChangeTopTab={handleChangeTopTab}
          viewMode={viewMode()}
          onChangeViewMode={(m) => void handleChangeViewMode(m)}
          panelMode={panelMode()}
          onChangePanelMode={handleChangePanelMode}
          debugSubMode={debugSubMode()}
          onChangeDebugSubMode={handleChangeDebugSubMode}
          selectedTarget={selectedTarget()}
          onSelectTarget={handleSelectTarget}
          debugStepInspectActive={debugStepInspectActive()}
          onClearDebugStepInspect={() => debugStepInspectActive.set(false)}
          highlightedTestCase={highlightedTestCase()}
          onDismissTestHighlight={() => highlightedTestCase.set(null)}
          highlightedEvalCase={highlightedEvalCase()}
          onDismissEvalHighlight={() => highlightedEvalCase.set(null)}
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
          running={running()}
          liveDetail={liveDetail()}
          onRun={() => void handleRun()}
          onOpenSavePreset={openSavePresetDialog}
          onRunTests={(wf, ws) => void runDirectAndCallerTests(wf, ws)}
          onSavedTest={handleSavedTest}
          onSavedEval={handleSavedEval}
        />
      </If>

      <WorkflowDialogs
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
