import { Clipboard, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { getQuickRunPresets, upsertQuickRunPreset } from "../lib/preferences";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { InferredInputField } from "../store/types";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Input,
  ModalDialog,
  pushToast,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../ui";
import {
  buildPayloadFromSchemaValues,
  initSchemaFormValues,
  SchemaInputForm,
} from "./SchemaInputForm";

export function NewRunDialog() {
  const store = useWorkbenchStore();
  const chosenWorkflow = signal<string | null>(null);
  const selectedPresetId = signal<string | null>(null);
  const mode = signal<"form" | "json">("form");
  const fieldValues = signal<Record<string, string>>({});
  const rawJson = signal("{}");
  const savingPresetOpen = signal(false);
  const presetTitle = signal("");
  const presetPinned = signal(true);
  const running = signal(false);

  // When applying a preset or deep-link/shortcut intent, preserve override until workflowDetail loads
  const pendingPresetInput = signal<Record<string, unknown> | null>(null);
  const pendingClipboardFill = signal(false);
  let lastAppliedIntentSeq = -1;

  const inputs = (): InferredInputField[] => {
    const det = store.workflows.selectedWorkflow();
    if (det && det.name === chosenWorkflow()) return det.inputs;
    return store.workflows.items().find((w) => w.name === chosenWorkflow())?.inputs ?? [];
  };

  const applyValueMapToForm = (fields: InferredInputField[], patch: Record<string, unknown>) => {
    const merged: Record<string, string> = { ...fieldValues() };
    for (const [k, v] of Object.entries(patch)) {
      if (v === undefined || v === null) continue;
      merged[k] = typeof v === "string" ? v : JSON.stringify(v);
    }
    fieldValues.set(merged);
    rawJson.set(JSON.stringify(buildPayloadFromSchemaValues(fields, merged), null, 2));
  };

  const pickTargetStringField = (
    fields: InferredInputField[],
    opts?: { preferImage?: boolean },
  ): InferredInputField | undefined => {
    const stringFields = fields.filter(
      (f) => f.field_type === "string" && !f.secret && f.enum_values.length === 0,
    );
    if (opts?.preferImage) {
      const imgField = stringFields.find((f) => f.format === "image");
      if (imgField) return imgField;
      return undefined;
    }
    const textFields = stringFields.filter((f) => f.format !== "image");
    const curVals = untracked(fieldValues);
    const emptyTextFields = textFields.filter((f) => !(curVals[f.name] ?? "").trim());
    return (
      emptyTextFields.find((f) => f.required) ??
      emptyTextFields[0] ??
      textFields.find((f) => f.required) ??
      textFields[0] ??
      stringFields.find((f) => f.required) ??
      stringFields[0]
    );
  };

  const fillFromClipboard = async (opts?: {
    silentIfEmpty?: boolean;
    currentFields?: InferredInputField[];
  }) => {
    const silent = Boolean(opts?.silentIfEmpty);
    const fields = opts?.currentFields ?? inputs();
    try {
      let hasText = false;
      try {
        hasText = await Clipboard.hasText();
      } catch {
        hasText = false;
      }
      if (hasText) {
        const text = await Clipboard.readText().catch(() => "");
        const trimmed = text.trim();
        if (trimmed) {
          if (trimmed.startsWith("{")) {
            try {
              const parsed = JSON.parse(trimmed);
              if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
                const obj = parsed as Record<string, unknown>;
                const knownKeys = new Set(fields.map((f) => f.name));
                const overlaps = Object.keys(obj).some((k) => knownKeys.has(k));
                if (mode() === "json" || fields.length === 0) {
                  rawJson.set(JSON.stringify(obj, null, 2));
                  if (overlaps) {
                    fieldValues.set(initSchemaFormValues(fields, obj));
                  }
                  return;
                }
                if (overlaps) {
                  applyValueMapToForm(fields, obj);
                  return;
                }
              }
            } catch {
              // Not JSON; fall through to plain text mapping
            }
          }

          const target = pickTargetStringField(fields);
          if (target) {
            mode.set("form");
            applyValueMapToForm(fields, { [target.name]: text });
            return;
          }
          if (!silent) {
            pushToast({
              title: L("No matching text input field in this workflow", "当前工作流没有匹配的文本输入字段"),
              tone: "info",
              timeoutMs: 2500,
            });
          }
          return;
        }
      }

      let hasImg = false;
      try {
        hasImg = await Clipboard.hasImage();
      } catch {
        hasImg = false;
      }
      if (hasImg) {
        const img = await Clipboard.readImage().catch(() => null);
        if (img?.url) {
          const imgField = pickTargetStringField(fields, { preferImage: true });
          if (imgField) {
            mode.set("form");
            applyValueMapToForm(fields, { [imgField.name]: img.url });
            return;
          }
          if (!silent) {
            pushToast({
              title: L(
                "Clipboard holds an image, but this workflow has no image field",
                "剪贴板中是图片，但当前工作流没有图片输入字段",
              ),
              tone: "info",
            });
          }
          return;
        }
      }

      const files = await Clipboard.readFiles().catch(() => [] as string[]);
      if (files.length > 0) {
        const rawUrl = files[0];
        let localPath = rawUrl;
        if (rawUrl.startsWith("file://")) {
          try {
            localPath = decodeURIComponent(rawUrl.slice("file://".length));
          } catch {
            localPath = rawUrl.slice("file://".length);
          }
        }
        const isImgPath = /\.(png|jpe?g|webp|gif)$/i.test(localPath);
        const target =
          (isImgPath ? pickTargetStringField(fields, { preferImage: true }) : undefined) ??
          pickTargetStringField(fields);
        if (target) {
          mode.set("form");
          applyValueMapToForm(fields, { [target.name]: localPath });
          return;
        }
      }

      if (!silent) {
        pushToast({
          title: L("Clipboard is empty", "剪贴板为空"),
          tone: "info",
          timeoutMs: 2000,
        });
      }
    } catch {
      if (!silent) {
        pushToast({
          title: L("Could not read system clipboard", "无法读取系统剪贴板"),
          tone: "warning",
          timeoutMs: 2500,
        });
      }
    }
  };

  effect(() => {
    if (!store.shell.isNewRunModalOpen()) {
      savingPresetOpen.set(false);
      selectedPresetId.set(null);
      pendingPresetInput.set(null);
      pendingClipboardFill.set(false);
      lastAppliedIntentSeq = -1;
      return;
    }
    const list = store.workflows.items();
    const intent = store.shell.quickRunLaunchIntent();
    if (intent && (intent.seq ?? 0) !== lastAppliedIntentSeq) {
      lastAppliedIntentSeq = intent.seq ?? 0;
      if (intent.input) {
        pendingPresetInput.set(intent.input);
      }
      if (intent.autoFillClipboard) {
        pendingClipboardFill.set(true);
      }
      const requested = intent.workflow?.trim() || null;
      const remembered = store.shell.lastQuickRunWorkflow();
      const validRemembered =
        remembered && list.some((w) => w.name === remembered) ? remembered : null;
      const target =
        (requested && list.some((w) => w.name === requested) ? requested : requested) ??
        untracked(chosenWorkflow) ??
        validRemembered ??
        list[0]?.name ??
        null;
      if (target && target !== untracked(chosenWorkflow)) {
        chosenWorkflow.set(target);
        void store.workflows.open(target);
      } else if (target && untracked(store.workflows.selectedWorkflow)?.name !== target) {
        void store.workflows.open(target);
      }
      return;
    }

    const remembered = store.shell.lastQuickRunWorkflow();
    const validRemembered =
      remembered && list.some((w) => w.name === remembered) ? remembered : null;
    const current = untracked(chosenWorkflow) ?? validRemembered ?? list[0]?.name ?? null;
    if (current && current !== untracked(chosenWorkflow)) {
      chosenWorkflow.set(current);
      void store.workflows.open(current);
    } else if (current && store.workflows.selectedWorkflow()?.name !== current) {
      void store.workflows.open(current);
    }
  });

  effect(() => {
    if (!store.shell.isNewRunModalOpen()) return;
    const _intentSeq = store.shell.quickRunLaunchIntent()?.seq ?? 0;
    const det = store.workflows.selectedWorkflow();
    if (!det || det.name !== chosenWorkflow()) return;
    const override = untracked(pendingPresetInput);
    const defaults = initSchemaFormValues(det.inputs, override ?? undefined);
    fieldValues.set(defaults);
    rawJson.set(JSON.stringify(override ?? buildPayloadFromSchemaValues(det.inputs, defaults), null, 2));
    if (override) {
      pendingPresetInput.set(null);
    }
    if (untracked(pendingClipboardFill)) {
      pendingClipboardFill.set(false);
      void fillFromClipboard({ silentIfEmpty: true, currentFields: det.inputs });
    }
  });

  const handleWorkflowChange = (wfName: string | null) => {
    selectedPresetId.set(null);
    pendingPresetInput.set(null);
    chosenWorkflow.set(wfName);
    if (wfName) {
      void store.workflows.open(wfName);
    }
  };

  const handlePickPreset = (presetId: string | null) => {
    selectedPresetId.set(presetId);
    if (!presetId) return;
    const preset = getQuickRunPresets().find((p) => p.id === presetId);
    if (!preset) return;
    pendingPresetInput.set(preset.input);
    chosenWorkflow.set(preset.workflow);
    const wfInputs =
      store.workflows.selectedWorkflow()?.name === preset.workflow
        ? store.workflows.selectedWorkflow()!.inputs
        : store.workflows.items().find((w) => w.name === preset.workflow)?.inputs ?? [];
    const filled = initSchemaFormValues(wfInputs, preset.input);
    fieldValues.set(filled);
    rawJson.set(JSON.stringify(preset.input ?? {}, null, 2));
    void store.workflows.open(preset.workflow);
  };

  const readCurrentPayload = (): Record<string, unknown> | null => {
    if (mode() === "json") {
      try {
        const parsed = JSON.parse(rawJson());
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          pushToast({
            title: L("Invalid input JSON", "输入 JSON 格式无效"),
            description: L("Input JSON must be an object.", "输入 JSON 必须是对象格式。"),
            tone: "danger",
          });
          return null;
        }
        return parsed as Record<string, unknown>;
      } catch (err) {
        pushToast({
          title: L("Invalid input JSON", "输入 JSON 格式无效"),
          description: err instanceof Error ? err.message : String(err),
          tone: "danger",
        });
        return null;
      }
    }
    return buildPayloadFromSchemaValues(inputs(), fieldValues());
  };

  const handleOpenSavePreset = () => {
    const wfName = chosenWorkflow();
    if (!wfName) return;
    if (!presetTitle().trim()) {
      presetTitle.set(wfName);
    }
    savingPresetOpen.set(!savingPresetOpen());
  };

  const handleConfirmSavePreset = () => {
    const wfName = chosenWorkflow();
    const title = presetTitle().trim();
    if (!wfName || !title) {
      pushToast({
        title: L("Enter a preset title", "请输入预设名称"),
        tone: "warning",
      });
      return;
    }
    const payload = readCurrentPayload();
    if (!payload) return;
    const saved = upsertQuickRunPreset({
      title,
      workflow: wfName,
      input: payload,
      pinned: presetPinned(),
    });
    selectedPresetId.set(saved.id);
    savingPresetOpen.set(false);
    presetTitle.set("");
    pushToast({
      title: L(`Saved preset "${saved.title}"`, `已保存快捷预设「${saved.title}」`),
      tone: "success",
      timeoutMs: 2500,
    });
  };

  const handleRun = async () => {
    const wfName = chosenWorkflow();
    if (!wfName || running()) return;
    const payload = readCurrentPayload();
    if (!payload) return;

    running.set(true);
    try {
      await store.runs.startRun({
        workspaceId: store.workspaces.activeWorkspaceId(),
        workflowName: wfName,
        input: payload,
        source: "studio",
        origin: "manual",
        switchToSessions: true,
      });
      store.shell.setLastQuickRunWorkflow(wfName);
      store.shell.setNewRunModalOpen(false);
    } catch (err) {
      pushToast({
        title: L("Failed to start workflow", "启动工作流失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      running.set(false);
    }
  };

  const workflowOptions = () =>
    store.workflows.items().map((w) => {
      const displayTitle = ((w as { title?: string | null }).title ?? "").trim() || w.name;
      return {
        value: w.name,
        title: w.description ? `${displayTitle} — ${w.description}` : displayTitle,
      };
    });

  const presetOptions = () =>
    getQuickRunPresets().map((p) => ({
      value: p.id,
      title: `${p.title} (${p.workflow})`,
    }));

  return (
    <ModalDialog
      open={store.shell.isNewRunModalOpen()}
      testID="new-run-dialog"
      width={540}
      title={L("Start Workflow Run", "启动工作流运行")}
      description={L(
        "Pick a workflow and fill in its inputs to start an isolated run.",
        "选择工作流并填写输入参数，发起一次独立上下文运行。",
      )}
      onOpenChange={(open) => store.shell.setNewRunModalOpen(open)}
    >
      <View style={{ gap: 14 }}>
        <If when={getQuickRunPresets().length > 0}>
          <Field label={L("Quick-Run Preset", "快捷运行预设")}>
            <SelectField
              testID="new-run-preset-select"
              value={selectedPresetId()}
              items={presetOptions()}
              searchable={presetOptions().length > 5}
              placeholder={L("Autofill from a saved preset…", "从已保存的预设快速填充…")}
              onChange={(val) => handlePickPreset(val)}
            />
          </Field>
        </If>

        <Field label={L("Workflow", "工作流")} required>
          <SelectField
            testID="new-run-workflow-select"
            value={chosenWorkflow()}
            items={workflowOptions()}
            searchable={workflowOptions().length > 5}
            placeholder={L("Select workflow…", "选择工作流…")}
            onChange={(val) => handleWorkflowChange(val)}
          />
        </Field>

        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
            {L("Input payload", "输入参数")}
          </Text>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button
              size="sm"
              variant="ghost"
              icon="copy"
              label={L("Paste from clipboard", "从剪贴板填入")}
              testID="new-run-paste-clipboard"
              disabled={!chosenWorkflow()}
              onPress={() => void fillFromClipboard()}
            />
            <Segmented
              size="small"
              value={mode()}
              options={[
                { value: "form", label: L("Form", "表单") },
                { value: "json", label: L("Raw JSON", "原始 JSON") },
              ]}
              onChange={(id) => {
                if (id === "json") {
                  rawJson.set(JSON.stringify(buildPayloadFromSchemaValues(inputs(), fieldValues()), null, 2));
                } else {
                  try {
                    const parsed = JSON.parse(rawJson()) as Record<string, unknown>;
                    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
                      fieldValues.set(initSchemaFormValues(inputs(), parsed));
                    }
                  } catch {
                    // preserve current form values if JSON is incomplete
                  }
                }
                mode.set(id);
              }}
            />
          </View>
        </View>

        <If
          when={mode() === "form"}
          else={
            <Textarea
              value={rawJson()}
              monospace
              placeholder='{"order_id": "ORD-2026001"}'
              onChange={(val) => rawJson.set(val)}
            />
          }
        >
          <Scroll style={{ maxHeight: 230 }}>
            <SchemaInputForm
              fields={inputs()}
              values={fieldValues()}
              onChange={(next) => fieldValues.set(next)}
              onSubmit={() => void handleRun()}
              testIdPrefix="new-run-field"
              defaultsToggleTestID="new-run-defaults-toggle"
              resetKey={store.shell.isNewRunModalOpen() ? chosenWorkflow() : null}
            />
          </Scroll>
        </If>

        {/* Inline Save as Preset bar */}
        <If when={savingPresetOpen()}>
          <View
            style={{
              padding: 12,
              borderRadius: corner.field,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: cardEdge(),
              backgroundColor: alpha(colors.text, 0.03),
              gap: 10,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Input
                testID="new-run-preset-title-input"
                value={presetTitle()}
                placeholder={L("Preset title…", "输入预设名称…")}
                onChange={(val) => presetTitle.set(val)}
                onSubmit={handleConfirmSavePreset}
                style={{ flex: 1 }}
              />
              <Button
                size="sm"
                variant="primary"
                label={L("Save", "保存")}
                testID="new-run-preset-confirm-btn"
                onPress={handleConfirmSavePreset}
              />
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L("Pin to Sidebar Quick Runs", "固定到侧栏「快捷运行」")}
              </Text>
              <Switch checked={presetPinned()} onChange={(val) => presetPinned.set(val)} />
            </View>
          </View>
        </If>

        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8, paddingTop: 4 }}>
          <Button
            variant="outline"
            size="sm"
            icon="pin"
            label={L("Save as preset", "保存为预设")}
            disabled={!chosenWorkflow()}
            testID="new-run-save-preset-btn"
            onPress={handleOpenSavePreset}
          />
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button variant="ghost" label={L("Cancel", "取消")} onPress={() => store.shell.setNewRunModalOpen(false)} />
            <Button
              variant="primary"
              icon="play"
              label={L("Run Workflow", "开始运行")}
              loading={running()}
              disabled={!chosenWorkflow()}
              testID="modal-start-run-btn"
              onPress={() => void handleRun()}
            />
          </View>
        </View>
      </View>
    </ModalDialog>
  );
}
