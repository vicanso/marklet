import { cleanup, effect, keymap, Scroll, signal, Text, View } from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import { StepTimeline } from "../components/StepTimeline";
import { WorkflowVisualBuilder } from "../components/WorkflowVisualBuilder";
import { L } from "../lib/i18n";
import {
  addCustomTemplate,
  type CustomWorkflowTemplate,
  type DefaultEditorMode,
  getCustomTemplates,
  getDefaultEditorMode,
  getEditorFontSize,
  getShowTestRunnerByDefault,
  getUiDensity,
  removeCustomTemplate,
  upsertQuickRunPreset,
} from "../lib/preferences";
import {
  budgetBadgeVariant,
  budgetUtilizationPct,
  formatBudgetBadgeLabel,
  formatBudgetResetHint,
  formatTokenCount,
  modelReadinessSuffix,
} from "../lib/workflowI18n";
import { isModelReady, pickDefaultReadyModel } from "../lib/workflowSerializer";
import {
  applyTemplateName,
  buildBranchSnippet,
  buildLlmStepSnippet,
  buildLoopEvaluateSnippet,
  buildToolStepLines,
  buildWorkflowTemplate,
  BUILTIN_WORKFLOW_TEMPLATES,
  insertStepIntoWorkflowMarkdown,
  upsertModelInFrontmatter,
  upsertScheduleInFrontmatter,
  type WorkflowTemplateId,
} from "../lib/workflowTemplates";
import {
  cancelRun,
  closeWorkflowEditor,
  createWorkflow,
  deleteWorkflow,
  getActiveWorkspaceId,
  getModels,
  getSecrets,
  getSelectedWorkflowName,
  getStreamingText,
  getTools,
  getWorkflowDetail,
  getWorkflowDraft,
  getWorkflowLiveDetail,
  getWorkflows,
  isSidebarOpen,
  isWorkflowEditorOpen,
  openRunDetail,
  openWorkflow,
  openWorkflowEditor,
  reconnectMcpServer,
  saveWorkflow,
  setSidebarOpen,
  setWorkflowDraft,
  startWorkflowRun,
  validateWorkflowDraft,
} from "../store/appStore";
import type { InferredInputField, WorkflowSummary } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  CodeEditor,
  Column,
  colors,
  confirmDestructiveAction,
  corner,
  DropdownMenu,
  duration,
  type EditorDiagnostic,
  Empty,
  Field,
  fill,
  hovered,
  Icon,
  IconButton,
  Input,
  MarkdownView,
  MenuRow,
  MenuSep,
  Meter,
  ModalDialog,
  mono,
  PageBar,
  press,
  pushToast,
  SearchField,
  Segmented,
  SelectField,
  Separator,
  SplitPane,
  SplitPaneGroup,
  Switch,
  Textarea,
  tints,
} from "../ui";

function buildDefaultInputValues(fields: InferredInputField[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const f of fields) {
    if (f.field_type === "boolean") {
      if (typeof f.default_value === "boolean") {
        out[f.name] = f.default_value;
      } else if (typeof f.default_value === "string") {
        out[f.name] = f.default_value.toLowerCase() === "true";
      } else {
        out[f.name] = false;
      }
    } else if (f.default_value !== undefined && f.default_value !== null) {
      out[f.name] = String(f.default_value);
    } else if (f.enum_values.length > 0) {
      out[f.name] = f.enum_values[0];
    } else {
      out[f.name] = "";
    }
  }
  return out;
}

function coerceTypedPayload(
  fields: InferredInputField[],
  rawMap: Record<string, unknown>,
): Record<string, unknown> {
  const fieldByName = new Map(fields.map((f) => [f.name, f]));
  const payload: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(rawMap)) {
    const def = fieldByName.get(key);
    if (!def) {
      payload[key] = val;
      continue;
    }
    if (def.field_type === "boolean") {
      payload[key] = typeof val === "boolean" ? val : String(val).toLowerCase() === "true";
    } else if (def.field_type === "number" || def.field_type === "integer") {
      const str = String(val ?? "").trim();
      if (str === "") {
        payload[key] = "";
      } else {
        const parsed = Number(str);
        payload[key] = Number.isFinite(parsed)
          ? def.field_type === "integer"
            ? Math.trunc(parsed)
            : parsed
          : str;
      }
    } else {
      payload[key] = val === undefined || val === null ? "" : String(val);
    }
  }
  return payload;
}

export function WorkflowsPage() {
  const viewMode = signal<DefaultEditorMode>(getDefaultEditorMode());
  const showTestRunner = signal<boolean>(getShowTestRunnerByDefault());
  const searchQuery = signal("");

  const inputMode = signal<"form" | "json">("form");
  const formFields = signal<Record<string, unknown>>({});
  const rawJson = signal("{}");
  const sessionId = signal("");
  const defaultsExpanded = signal(false);
  const advancedOpen = signal(false);
  const saving = signal(false);
  const running = signal(false);
  const cancelling = signal(false);
  const reconnectingMcp = signal(false);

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

  // Keep user preference changes reactive
  effect(() => {
    viewMode.set(getDefaultEditorMode());
  });
  effect(() => {
    showTestRunner.set(getShowTestRunnerByDefault());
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
    const defaults = buildDefaultInputValues(det.inputs);
    if (hydratedInputKey !== key) {
      hydratedInputKey = key;
      formFields.set(defaults);
      rawJson.set(JSON.stringify(coerceTypedPayload(det.inputs, defaults), null, 2));
      defaultsExpanded.set(false);
      advancedOpen.set(false);
      return;
    }
    // Preserve user-typed values while adding newly declared input fields
    const current = formFields();
    let changed = false;
    const merged: Record<string, unknown> = { ...current };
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
  });

  const handleSave = async () => {
    const name = getSelectedWorkflowName();
    if (!name || saving()) return;
    saving.set(true);
    try {
      const saved = await saveWorkflow(name, getWorkflowDraft());
      savedMarkdown.set(saved.raw_markdown);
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
    return coerceTypedPayload(det?.inputs ?? [], formFields());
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

  const handleCancelLiveRun = async () => {
    const traceId = liveDetail()?.run.trace_id;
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

  const openNewWorkflowModal = () => {
    newWorkflowName.set("");
    newWorkflowModel.set(pickDefaultReadyModel(getModels(), getSecrets()));
    newWorkflowTemplate.set("simple");
    selectedCustomTemplateId.set(null);
    createModalOpen.set(true);
  };

  const handleCreate = async () => {
    const name = newWorkflowName().trim();
    if (!name) return;
    try {
      const chosenModel = newWorkflowModel() || pickDefaultReadyModel(getModels(), getSecrets());
      const customId = selectedCustomTemplateId();
      let content: string;
      if (customId) {
        const tpl = getCustomTemplates().find((t) => t.id === customId);
        if (tpl) {
          content = upsertModelInFrontmatter(applyTemplateName(tpl.markdown, name), chosenModel);
        } else {
          content = buildWorkflowTemplate({
            name,
            template: newWorkflowTemplate(),
            defaultModel: chosenModel,
            firstTool: getTools()[0] ?? null,
          });
        }
      } else {
        content = buildWorkflowTemplate({
          name,
          template: newWorkflowTemplate(),
          defaultModel: chosenModel,
          firstTool: getTools()[0] ?? null,
        });
      }
      await createWorkflow(name, content);
      newWorkflowName.set("");
      newWorkflowTemplate.set("simple");
      selectedCustomTemplateId.set(null);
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

  const handleQuickRunFromList = async (wf: WorkflowSummary) => {
    if (wf.error_count > 0) return;
    try {
      const defaults = buildDefaultInputValues(wf.inputs);
      const payload = coerceTypedPayload(wf.inputs, defaults);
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

  const openSaveTemplateDialog = async (source: { name: string; description?: string | null; markdown?: string }) => {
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

  const allDiagnostics = () => getWorkflowDetail()?.diagnostics ?? [];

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
      if (isDirty()) {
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

  const newWorkflowModelOptions = () => {
    const secs = getSecrets();
    const list = getModels().map((m) => {
      const ready = isModelReady(m, secs);
      return {
        value: m.name,
        title: `${m.name} · ${modelReadinessSuffix(ready, m.provider === "mock")}`,
      };
    });
    if (list.length === 0) {
      return [{ value: "mock-smart", title: "mock-smart" }];
    }
    return list;
  };

  const selectedBuiltinSummary = () => {
    const desc = BUILTIN_WORKFLOW_TEMPLATES.find((t) => t.id === newWorkflowTemplate());
    if (!desc) return "";
    return L(desc.summaryEn, desc.summaryZh);
  };

  const liveDetail = () => getWorkflowLiveDetail();
  const liveOutput = () => {
    const d = liveDetail();
    if (!d) return "";
    const stream = getStreamingText(d.run.trace_id);
    if (d.run.status === "running" && stream) return stream;
    if (d.run.final_output) return d.run.final_output;
    if (stream) return stream;
    if (d.run.error) return `> **${L("Error", "错误")}:** ${d.run.error}`;
    if (d.run.status === "cancelled") {
      return L("_Run was cancelled._", "_运行已中止。_");
    }
    return d.run.status === "waiting_approval"
      ? L("_Paused for tool approval above._", "_已暂停，请先处理上方的工具审批。_")
      : L("_Running workflow steps…_", "_正在执行工作流步骤…_");
  };

  const isLiveRunActive = () => {
    const st = liveDetail()?.run.status;
    return st === "running" || st === "waiting_approval";
  };

  const showLiveOutputAboveSteps = () => {
    const d = liveDetail();
    if (!d) return false;
    if (d.run.status === "waiting_approval") return false;
    return (
      !isLiveRunActive() ||
      Boolean(d.run.final_output) ||
      Boolean(d.run.error) ||
      Boolean(getStreamingText(d.run.trace_id))
    );
  };

  const isDefaultedOptionalInput = (f: InferredInputField): boolean =>
    !f.required &&
    f.default_value !== undefined &&
    f.default_value !== null &&
    String(f.default_value) !== "";

  const partitionedInputs = () => {
    const all = getWorkflowDetail()?.inputs ?? [];
    const defaulted = all.filter(isDefaultedOptionalInput);
    if (defaulted.length > 2) {
      return {
        primary: all.filter((f) => !isDefaultedOptionalInput(f)),
        defaulted,
      };
    }
    return { primary: all, defaulted: [] as InferredInputField[] };
  };

  const renderTestInputField = (field: () => InferredInputField) => (
    <Field
      label={field().title}
      required={field().required}
      description={field().description ?? undefined}
    >
      <If
        when={field().enum_values.length > 0}
        else={
          <If
            when={field().field_type === "boolean"}
            else={
              <Input
                value={String(formFields()[field().name] ?? "")}
                placeholder={
                  field().field_type === "number" || field().field_type === "integer"
                    ? "0"
                    : field().name
                }
                onChange={(val) =>
                  formFields.update((prev) => ({
                    ...prev,
                    [field().name]: val,
                  }))
                }
              />
            }
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10, paddingVertical: 4 }}>
              <Switch
                checked={Boolean(formFields()[field().name])}
                label={field().title}
                onChange={(checked) =>
                  formFields.update((prev) => ({
                    ...prev,
                    [field().name]: checked,
                  }))
                }
              />
              <Text style={{ fontFamily: mono, fontSize: 13, color: colors.muted }}>
                {Boolean(formFields()[field().name]) ? "true" : "false"}
              </Text>
            </View>
          </If>
        }
      >
        <SelectField
          value={String(formFields()[field().name] ?? "") || null}
          items={field().enum_values.map((v) => ({ value: v, title: v }))}
          placeholder={field().name}
          onChange={(val) =>
            formFields.update((prev) => ({
              ...prev,
              [field().name]: val ?? "",
            }))
          }
        />
      </If>
    </Field>
  );

  const editorDisplayTitle = () =>
    getWorkflowDetail()?.parsed?.name?.trim() ||
    getWorkflowDetail()?.name ||
    getSelectedWorkflowName() ||
    "";

  const isCompact = () => getUiDensity() === "compact";

  return (
    <View style={{ flex: 1 }}>
      <If
        when={isWorkflowEditorOpen()}
        else={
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
                onPress={openNewWorkflowModal}
              />
            </PageBar>

            <Scroll style={{ flex: 1 }}>
              <Column gap={14}>
                <If when={getWorkflows().length > 0}>
                  <SearchField
                    testID="wf-search-input"
                    value={searchQuery()}
                    placeholder={L("Search workflows by name, description, or model…", "按名称、描述或模型筛选工作流…")}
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
                          onPress={openNewWorkflowModal}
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
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 }}>
                                <If when={Boolean(wf().schedule?.enabled)}>
                                  <Badge size="sm" variant="info" label={wf().schedule!.expression} />
                                </If>
                                <If when={Boolean(wf().token_budget_status?.enabled)}>
                                  <View testID={`wf-list-budget-${wf().name}`}>
                                    <Badge
                                      size="sm"
                                      variant={budgetBadgeVariant(wf().token_budget_status!)}
                                      label={formatBudgetBadgeLabel(wf().token_budget_status!)}
                                    />
                                  </View>
                                </If>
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
                            <View style={{ flexDirection: "row", alignItems: "center", gap: 2, flexShrink: 0 }}>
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
                                  void openSaveTemplateDialog({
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
        }
      >
        <PageBar
          back={{ label: L("Workflows", "工作流"), onPress: closeWorkflowEditor }}
          title={editorDisplayTitle()}
          detail={
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6, minWidth: 0, flexShrink: 1 }}>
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
              <If when={Boolean(getWorkflowDetail()?.token_budget_status?.enabled)}>
                <View testID="wf-editor-budget-badge">
                  <Badge
                    size="sm"
                    variant={budgetBadgeVariant(getWorkflowDetail()!.token_budget_status!)}
                    label={formatBudgetBadgeLabel(getWorkflowDetail()!.token_budget_status!)}
                  />
                </View>
              </If>
              <If when={isDirty()}>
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
              value={viewMode()}
              options={[
                { value: "visual", label: L("Visual", "可视化"), testID: "wf-view-visual" },
                { value: "split", label: L("Split", "分栏"), testID: "wf-view-split" },
                { value: "editor", label: L("Markdown", "源码"), testID: "wf-view-editor" },
              ]}
              onChange={(v) => viewMode.set(v)}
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
                    applySnippetToDraft(upsertScheduleInFrontmatter(getWorkflowDraft(), "every 5m"))
                  }
                />
                <MenuRow
                  icon="bot"
                  label={L("Insert LLM step", "插入 LLM 推理步骤")}
                  onSelect={() => {
                    const snip = buildLlmStepSnippet(
                      (getWorkflowDetail()?.parsed?.steps ?? []).map((s) => s.id),
                    );
                    applySnippetToDraft(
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
                    applySnippetToDraft(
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
                    applySnippetToDraft(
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
                          applySnippetToDraft(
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
                void openSaveTemplateDialog({
                  name: getWorkflowDetail()?.parsed?.name ?? getSelectedWorkflowName() ?? "template",
                  description: getWorkflowDetail()?.parsed?.description,
                  markdown: getWorkflowDraft(),
                })
              }
            />
            <IconButton
              icon="panel-right"
              size="sm"
              selected={showTestRunner()}
              label={L("Toggle Test Runner", "展开/收起调试运行")}
              testID="wf-toggle-runner-btn"
              onPress={() => showTestRunner.update((v) => !v)}
            />
            <Button
              size="sm"
              variant={isDirty() ? "primary" : "outline"}
              icon="save"
              label={L("Save", "保存")}
              kbd={keymap.label("mod+s") || "⌘S"}
              loading={saving()}
              testID="save-workflow-btn"
              onPress={() => void handleSave()}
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
                {/* Inline Diagnostics Banner (visible across Visual, Split, and Markdown modes) */}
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
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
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
                        <If when={viewMode() !== "editor" && !hasOnlyMcpUnavailableDiags()}>
                          <Button
                            size="sm"
                            variant="outline"
                            label={L("Fix in Markdown", "前往源码修复")}
                            testID="wf-diag-fix-btn"
                            onPress={() => viewMode.set("editor")}
                          />
                        </If>
                      </View>
                    </View>

                    <View style={{ gap: 3, paddingLeft: 23 }}>
                      <Each
                        of={allDiagnostics().slice(0, 3)}
                        key={(d, i) => `${d.line}:${d.code}:${i}`}
                      >
                        {(diag) => (
                          <Text
                            style={{
                              fontFamily: mono,
                              fontSize: 12,
                              color: diag().severity === "error" ? colors.danger : colors.text,
                              numberOfLines: 2,
                            }}
                          >
                            {`L${diag().line + 1} [${diag().code}] ${diag().message}`}
                          </Text>
                        )}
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

                <If when={viewMode() === "visual"}>
                  <WorkflowVisualBuilder
                    detail={getWorkflowDetail()}
                    rawMarkdown={getWorkflowDraft()}
                    models={getModels()}
                    secrets={getSecrets()}
                    tools={getTools()}
                    workflows={getWorkflows()}
                    budgetStatus={getWorkflowDetail()?.token_budget_status}
                    onChangeMarkdown={handleDraftChange}
                    onSwitchToMarkdown={() => viewMode.set("editor")}
                  />
                </If>

                <If when={viewMode() === "split"}>
                  <SplitPaneGroup axis="vertical">
                    <SplitPane minSize={200} style={{ backgroundColor: colors.background }}>
                      <CodeEditor
                        flex
                        language="markdown"
                        fontSize={getEditorFontSize()}
                        value={getWorkflowDraft()}
                        diagnostics={editorDiagnostics()}
                        onChange={handleDraftChange}
                      />
                    </SplitPane>
                    <SplitPane size={340} minSize={180} style={{ backgroundColor: colors.background }}>
                      <WorkflowVisualBuilder
                        compact
                        detail={getWorkflowDetail()}
                        rawMarkdown={getWorkflowDraft()}
                        models={getModels()}
                        secrets={getSecrets()}
                        tools={getTools()}
                        workflows={getWorkflows()}
                        budgetStatus={getWorkflowDetail()?.token_budget_status}
                        onChangeMarkdown={handleDraftChange}
                        onSwitchToMarkdown={() => viewMode.set("editor")}
                      />
                    </SplitPane>
                  </SplitPaneGroup>
                </If>

                <If when={viewMode() === "editor"}>
                  <CodeEditor
                    flex
                    language="markdown"
                    fontSize={getEditorFontSize()}
                    value={getWorkflowDraft()}
                    diagnostics={editorDiagnostics()}
                    onChange={handleDraftChange}
                  />
                </If>
              </View>
            </If>
          </SplitPane>

          {/* Right: Collapsible Test Runner + Live Output */}
          <If when={showTestRunner()}>
            <SplitPane
              size={380}
              minSize={300}
              maxSize={520}
              style={{ backgroundColor: colors.background }}
            >
              <Scroll style={{ flex: 1 }}>
                <View testID="wf-test-runner-pane" style={{ padding: 20, gap: 16 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
                      {L("Test run", "调试运行")}
                    </Text>
                    <Segmented
                      size="small"
                      value={inputMode()}
                      options={[
                        { value: "form", label: L("Form", "表单") },
                        { value: "json", label: "JSON" },
                      ]}
                      onChange={(v) => {
                        if (v === "json") {
                          const payload = coerceTypedPayload(
                            getWorkflowDetail()?.inputs ?? [],
                            formFields(),
                          );
                          rawJson.set(JSON.stringify(payload, null, 2));
                        }
                        inputMode.set(v);
                      }}
                    />
                  </View>

                  {/* Live Token Budget Telemetry & Tripped-Breaker Strip */}
                  <If when={Boolean(getWorkflowDetail()?.token_budget_status?.enabled)}>
                    {(() => {
                      const status = () => getWorkflowDetail()?.token_budget_status ?? null;
                      const pct = () => (status() ? budgetUtilizationPct(status()!) : null);
                      const resetHint = () => formatBudgetResetHint(status()?.resets_at);
                      return (
                        <View
                          testID="wf-runner-budget-strip"
                          style={{
                            padding: 10,
                            borderRadius: corner.item,
                            borderCurve: "continuous",
                            borderWidth: 1,
                            borderColor: status()?.exceeded
                              ? alpha(colors.danger, 0.35)
                              : cardEdge(),
                            backgroundColor: status()?.exceeded ? tints.danger : colors.inset,
                            gap: 6,
                          }}
                        >
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                            <Icon
                              name="shield"
                              size={13}
                              tint={status()?.exceeded ? colors.danger : colors.muted}
                            />
                            <Text
                              style={{
                                flex: 1,
                                fontSize: 12,
                                fontWeight: "600",
                                color: status()?.exceeded ? colors.danger : colors.text,
                              }}
                            >
                              {status()?.exceeded
                                ? L("Token budget tripped", "Token 预算已熔断")
                                : L(`Budget (${status()?.window ?? "1h"})`, `预算 (${status()?.window ?? "1h"})`)}
                            </Text>
                            <If when={Boolean(status())}>
                              <Badge
                                size="sm"
                                variant={budgetBadgeVariant(status()!)}
                                label={formatBudgetBadgeLabel(status()!)}
                              />
                            </If>
                          </View>
                          <If when={pct() !== null}>
                            <Meter
                              value={(pct() ?? 0) / 100}
                              tone={
                                status()?.exceeded
                                  ? "danger"
                                  : (pct() ?? 0) >= 80
                                    ? "warn"
                                    : "accent"
                              }
                            />
                          </If>
                          <If when={Boolean(status()?.exceeded) || Boolean(resetHint())}>
                            <Text
                              style={{
                                fontSize: 11.5,
                                color: status()?.exceeded ? colors.danger : colors.faint,
                                fontVariant: ["tabular-nums"],
                              }}
                            >
                              {status()?.exceeded
                                ? resetHint()
                                  ? L(
                                      `Cap reached (${formatTokenCount(status()?.used_tokens ?? 0)} used). ${resetHint()}.`,
                                      `已达窗口上限（已用 ${formatTokenCount(status()?.used_tokens ?? 0)}），${resetHint()}。`,
                                    )
                                  : L(
                                      `Cap reached (${formatTokenCount(status()?.used_tokens ?? 0)} used); new runs blocked.`,
                                      `已达窗口上限（已用 ${formatTokenCount(status()?.used_tokens ?? 0)}），暂停触发新运行。`,
                                    )
                                : resetHint()}
                            </Text>
                          </If>
                        </View>
                      );
                    })()}
                  </If>

                  <If
                    when={inputMode() === "form"}
                    else={
                      <Textarea
                        value={rawJson()}
                        monospace
                        minHeight={130}
                        onChange={(val) => rawJson.set(val)}
                      />
                    }
                  >
                    <View style={{ gap: 12 }}>
                      <If when={(getWorkflowDetail()?.inputs ?? []).length === 0}>
                        <Text style={{ fontSize: 13, color: colors.muted }}>
                          {L(
                            "No input fields inferred; switch to JSON if passing custom arguments.",
                            "未扫描到输入变量；如需传入自定义参数请切换到 JSON。",
                          )}
                        </Text>
                      </If>

                      <Each of={partitionedInputs().primary} key={(f) => f.name}>
                        {(field) => renderTestInputField(field)}
                      </Each>

                      <If when={partitionedInputs().defaulted.length > 0}>
                        <View
                          style={{
                            borderRadius: corner.item,
                            borderCurve: "continuous",
                            borderWidth: 1,
                            borderColor: cardEdge(),
                            overflow: "hidden",
                          }}
                        >
                          <View
                            role="button"
                            testID="wf-runner-defaults-toggle"
                            accessibilityLabel={L("Default config parameters", "默认配置参数")}
                            accessibilityState={{ expanded: defaultsExpanded() }}
                            onPress={() => defaultsExpanded.update((v) => !v)}
                            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
                            style={{
                              flexDirection: "row",
                              alignItems: "center",
                              gap: 6,
                              paddingHorizontal: 10,
                              paddingVertical: 8,
                            }}
                          >
                            <Icon
                              name={defaultsExpanded() ? "chevron-down" : "chevron"}
                              size={13}
                              tint={colors.faint}
                            />
                            <Text style={{ flex: 1, fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
                              {L(
                                `Default config (${partitionedInputs().defaulted.length})`,
                                `默认配置参数 (${partitionedInputs().defaulted.length})`,
                              )}
                            </Text>
                          </View>
                          <If when={defaultsExpanded()}>
                            <View
                              style={{
                                padding: 10,
                                gap: 10,
                                borderTopWidth: 1,
                                borderTopColor: cardEdge(),
                                backgroundColor: colors.inset,
                              }}
                            >
                              <Each of={partitionedInputs().defaulted} key={(f) => f.name}>
                                {(field) => renderTestInputField(field)}
                              </Each>
                            </View>
                          </If>
                        </View>
                      </If>
                    </View>
                  </If>

                  {/* Collapsible Advanced Options (Session ID) */}
                  <View style={{ gap: 8 }}>
                    <View
                      role="button"
                      testID="wf-runner-advanced-toggle"
                      accessibilityLabel={L("Advanced options", "高级选项")}
                      accessibilityState={{ expanded: advancedOpen() }}
                      onPress={() => advancedOpen.update((v) => !v)}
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
                        name={advancedOpen() ? "chevron-down" : "chevron"}
                        size={13}
                        tint={colors.faint}
                      />
                      <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
                        {L("Advanced options", "高级选项")}
                      </Text>
                      <If when={Boolean(sessionId().trim())}>
                        <Badge size="sm" variant="info" label={L("Session set", "已指定会话")} />
                      </If>
                    </View>
                    <If when={advancedOpen()}>
                      <Field label={L("Session ID (optional)", "会话 ID（可选）")}>
                        <Input
                          testID="wf-runner-session-id-input"
                          value={sessionId()}
                          placeholder={L("Auto-generated if empty", "留空将自动生成")}
                          onChange={(val) => sessionId.set(val)}
                        />
                      </Field>
                    </If>
                  </View>

                  <View style={{ gap: 8 }}>
                    <View style={{ flexDirection: "row", gap: 8 }}>
                      <Button
                        variant="primary"
                        icon="play"
                        label={L("Run workflow", "运行工作流")}
                        kbd="⌘↵"
                        grow
                        loading={running()}
                        disabled={errorCount() > 0 || !getSelectedWorkflowName()}
                        testID="studio-run-workflow-btn"
                        onPress={() => void handleRun()}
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
                        onPress={openSavePresetDialog}
                      />
                    </View>
                  </View>

                  <If when={Boolean(liveDetail())}>
                    <Separator />
                    <View style={{ gap: 12 }}>
                      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 6, flexWrap: "wrap" }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                          <Text style={{ fontSize: 13, fontWeight: "600", color: colors.muted }}>
                            {L("Live run", "实时运行")}
                          </Text>
                          <Badge
                            label={
                              liveDetail()!.run.status === "waiting_approval"
                                ? L("waiting approval", "等待审批")
                                : liveDetail()!.run.status === "running"
                                  ? L("running", "运行中")
                                  : liveDetail()!.run.status === "completed"
                                    ? L("completed", "已完成")
                                    : liveDetail()!.run.status === "failed"
                                      ? L("failed", "失败")
                                      : liveDetail()!.run.status === "rejected"
                                        ? L("rejected", "已拒绝")
                                        : liveDetail()!.run.status === "cancelled"
                                          ? L("cancelled", "已中止")
                                          : liveDetail()!.run.status
                            }
                            variant={
                              liveDetail()!.run.status === "waiting_approval"
                                ? "warn"
                                : liveDetail()!.run.status === "failed" ||
                                    liveDetail()!.run.status === "rejected"
                                  ? "danger"
                                  : liveDetail()!.run.status === "running"
                                    ? "info"
                                    : "neutral"
                            }
                          />
                        </View>

                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                          <If when={isLiveRunActive()}>
                            <Button
                              size="sm"
                              variant="danger"
                              icon="cancel"
                              label={L("Cancel", "中止运行")}
                              loading={cancelling()}
                              testID="wf-live-cancel-btn"
                              onPress={() => void handleCancelLiveRun()}
                            />
                          </If>
                          <Button
                            size="sm"
                            variant="ghost"
                            icon="activity"
                            label={L("Full detail", "查看完整详情")}
                            testID="wf-live-open-detail-btn"
                            onPress={() => void openRunDetail(liveDetail()!.run.trace_id)}
                          />
                        </View>
                      </View>

                      <Each of={liveDetail()!.approvals} key={(a) => a.approval_id}>
                        {(apr) => <ApprovalCard approval={apr()} />}
                      </Each>

                      <If
                        when={showLiveOutputAboveSteps()}
                        else={
                          <>
                            <StepTimeline compact steps={liveDetail()!.steps} />
                            <MarkdownView
                              markdown={liveOutput()}
                              streaming={liveDetail()!.run.status === "running"}
                            />
                          </>
                        }
                      >
                        <View testID="wf-live-output-section" style={{ gap: 6 }}>
                          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                            {L("Final output", "最终输出")}
                          </Text>
                          <MarkdownView
                            markdown={liveOutput()}
                            streaming={liveDetail()!.run.status === "running"}
                          />
                        </View>
                        <If when={liveDetail()!.steps.length > 0}>
                          <View style={{ gap: 6 }}>
                            <Text style={{ fontSize: 12, fontWeight: "600", color: colors.faint }}>
                              {L("Steps", "执行步骤")}
                            </Text>
                            <StepTimeline compact steps={liveDetail()!.steps} />
                          </View>
                        </If>
                      </If>
                    </View>
                  </If>
                </View>
              </Scroll>
            </SplitPane>
          </If>
        </SplitPaneGroup>
      </If>

      {/* New Workflow Modal */}
      <ModalDialog
        open={createModalOpen()}
        testID="new-workflow-dialog"
        width={540}
        title={L("New Markdown Workflow", "新建 Markdown 工作流")}
        description={L(
          "Creates a declarative workflow file under workflows/.",
          "在 workflows/ 目录下创建声明式工作流文件。",
        )}
        onOpenChange={(open) => createModalOpen.set(open)}
      >
        <View style={{ gap: 14 }}>
          <Field
            label={L("Workflow Identifier", "工作流标识")}
            required
            description={L(
              "Lowercase letters, numbers, and underscores",
              "支持英文、数字、下划线或中文名称",
            )}
          >
            <Input
              testID="new-wf-name-input"
              value={newWorkflowName()}
              placeholder={L("e.g. billing_inquiry", "例如 billing_inquiry")}
              onChange={(val) => newWorkflowName.set(val)}
              onSubmit={() => void handleCreate()}
            />
          </Field>

          <Field
            label={L("Default Model", "默认模型")}
            description={L(
              "Defaults to a ready model so the workflow can run immediately.",
              "默认选中已就绪模型，创建后即可直接调试运行。",
            )}
          >
            <SelectField
              testID="new-wf-model-select"
              value={newWorkflowModel()}
              items={newWorkflowModelOptions()}
              placeholder={L("Select model", "选择模型")}
              onChange={(val) => {
                if (val) newWorkflowModel.set(val);
              }}
            />
          </Field>

          <Field
            label={L("Built-in Template", "内置起始模板")}
            description={selectedBuiltinSummary()}
          >
            <Segmented
              size="regular"
              fill
              value={newWorkflowTemplate()}
              options={[
                {
                  value: "simple",
                  label: L("Single Step", "基础单步"),
                  testID: "wf-template-simple",
                },
                {
                  value: "tool_pipeline",
                  label: L("Tool Pipeline", "工具采集"),
                  testID: "wf-template-tool_pipeline",
                },
                {
                  value: "decision_loop",
                  label: L("Decision Loop", "决策循环"),
                  testID: "wf-template-decision_loop",
                },
                {
                  value: "composable_loop_router",
                  label: L("Composable Loop", "可组合循环"),
                  testID: "wf-template-composable_loop_router",
                },
              ]}
              onChange={(v) => {
                newWorkflowTemplate.set(v);
                selectedCustomTemplateId.set(null);
              }}
            />
          </Field>

          <If when={getCustomTemplates().length > 0}>
            <View style={{ gap: 6 }}>
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {L("My Custom Templates", "我的自定义模板")}
              </Text>
              <View
                style={{
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  overflow: "hidden",
                }}
              >
                <Each of={getCustomTemplates()} key={(t: CustomWorkflowTemplate) => t.id}>
                  {(tpl, idx) => {
                    const selected = () => selectedCustomTemplateId() === tpl().id;
                    return (
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          gap: 8,
                          paddingHorizontal: 10,
                          paddingVertical: 8,
                          borderTopWidth: idx() === 0 ? 0 : 1,
                          borderTopColor: cardEdge(),
                          backgroundColor: selected() ? tints.info : "transparent",
                        }}
                      >
                        <View
                          role="button"
                          testID={`wf-custom-tpl-${tpl().id}`}
                          onPress={() =>
                            selectedCustomTemplateId.set(selected() ? null : tpl().id)
                          }
                          hoverStyle={
                            selected()
                              ? undefined
                              : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
                          }
                          style={{
                            flex: 1,
                            minWidth: 0,
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 8,
                            paddingVertical: 2,
                            borderRadius: corner.icon,
                          }}
                        >
                          <Icon
                            name={selected() ? "check" : "bookmark"}
                            size={14}
                            tint={selected() ? colors.info : colors.muted}
                          />
                          <View style={{ flex: 1, minWidth: 0 }}>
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
                                style={{ fontSize: 12, color: colors.muted, numberOfLines: 1 }}
                              >
                                {tpl().description}
                              </Text>
                            </If>
                          </View>
                        </View>
                        <IconButton
                          icon="trash"
                          size="sm"
                          label={L("Delete template", "删除模板")}
                          onPress={() => {
                            if (selected()) selectedCustomTemplateId.set(null);
                            removeCustomTemplate(tpl().id);
                          }}
                        />
                      </View>
                    );
                  }}
                </Each>
              </View>
            </View>
          </If>

          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => createModalOpen.set(false)}
            />
            <Button
              variant="primary"
              label={L("Create", "创建")}
              testID="create-workflow-submit-btn"
              onPress={() => void handleCreate()}
            />
          </View>
        </View>
      </ModalDialog>

      {/* Save as Custom Template Modal */}
      <ModalDialog
        open={templateModalOpen()}
        testID="save-template-dialog"
        width={460}
        title={L("Save as Custom Template", "保存为自定义模板")}
        description={L(
          "Reuse this workflow structure when creating new workflows.",
          "保存当前工作流骨架，新建工作流时可直接复用。",
        )}
        onOpenChange={(open) => templateModalOpen.set(open)}
      >
        <View style={{ gap: 14 }}>
          <Field label={L("Template Name", "模板名称")} required>
            <Input
              testID="template-name-input"
              value={templateName()}
              placeholder={L("e.g. Support Triage Pipeline", "例如：工单分类流水线")}
              onChange={(val) => templateName.set(val)}
              onSubmit={handleSaveCustomTemplate}
            />
          </Field>
          <Field label={L("Description (optional)", "模板说明（可选）")}>
            <Input
              testID="template-desc-input"
              value={templateDesc()}
              placeholder={L("Short note on when to use this template", "简短说明适用场景")}
              onChange={(val) => templateDesc.set(val)}
              onSubmit={handleSaveCustomTemplate}
            />
          </Field>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => templateModalOpen.set(false)}
            />
            <Button
              variant="primary"
              label={L("Save template", "保存模板")}
              testID="save-template-submit-btn"
              disabled={!templateName().trim()}
              onPress={handleSaveCustomTemplate}
            />
          </View>
        </View>
      </ModalDialog>

      {/* Save as Quick-Run Preset Modal */}
      <ModalDialog
        open={presetModalOpen()}
        testID="save-preset-dialog"
        width={440}
        title={L("Save Quick-Run Preset", "保存快捷运行预设")}
        description={L(
          "Launch this workflow with your current test inputs in 1 click.",
          "保存当前调试参数，在侧栏或命令面板中一键触发运行。",
        )}
        onOpenChange={(open) => presetModalOpen.set(open)}
      >
        <View style={{ gap: 14 }}>
          <Field label={L("Preset Title", "预设名称")} required>
            <Input
              testID="preset-title-input"
              value={presetTitle()}
              placeholder={L("e.g. Refund Demo ORD-2026001", "例如：售后退款演示")}
              onChange={(val) => presetTitle.set(val)}
              onSubmit={handleSavePreset}
            />
          </Field>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 13.5, color: colors.text }}>
              {L("Pin to Sidebar Quick Runs", "固定到侧栏「快捷运行」")}
            </Text>
            <Switch
              testID="preset-pinned-switch"
              checked={presetPinned()}
              label={L("Pin to Sidebar", "固定到侧栏")}
              onChange={(checked) => presetPinned.set(checked)}
            />
          </View>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => presetModalOpen.set(false)}
            />
            <Button
              variant="primary"
              label={L("Save preset", "保存预设")}
              testID="save-preset-submit-btn"
              disabled={!presetTitle().trim()}
              onPress={handleSavePreset}
            />
          </View>
        </View>
      </ModalDialog>
    </View>
  );
}
