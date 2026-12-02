import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { getQuickRunPresets, upsertQuickRunPreset } from "../lib/preferences";
import {
  getActiveWorkspaceId,
  getWorkflowDetail,
  getWorkflows,
  isNewRunModalOpen,
  openWorkflow,
  setNewRunModalOpen,
  startWorkflowRun,
} from "../store/appStore";
import type { InferredInputField } from "../store/types";
import {
  alpha,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  Field,
  Icon,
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
  const chosenWorkflow = signal<string | null>(null);
  const selectedPresetId = signal<string | null>(null);
  const mode = signal<"form" | "json">("form");
  const fieldValues = signal<Record<string, string>>({});
  const rawJson = signal("{}");
  const sessionId = signal("");
  const advancedOpen = signal(false);
  const savingPresetOpen = signal(false);
  const presetTitle = signal("");
  const presetPinned = signal(true);
  const running = signal(false);

  // When applying a preset, keep pending override so workflowDetail load preserves it
  const pendingPresetInput = signal<Record<string, unknown> | null>(null);

  effect(() => {
    if (!isNewRunModalOpen()) {
      savingPresetOpen.set(false);
      advancedOpen.set(false);
      selectedPresetId.set(null);
      pendingPresetInput.set(null);
      return;
    }
    const list = getWorkflows();
    const current = chosenWorkflow() ?? list[0]?.name ?? null;
    if (current && current !== chosenWorkflow()) {
      chosenWorkflow.set(current);
      void openWorkflow(current);
    }
  });

  const inputs = (): InferredInputField[] => {
    const det = getWorkflowDetail();
    if (det && det.name === chosenWorkflow()) return det.inputs;
    return getWorkflows().find((w) => w.name === chosenWorkflow())?.inputs ?? [];
  };

  effect(() => {
    const det = getWorkflowDetail();
    if (!det || det.name !== chosenWorkflow()) return;
    const override = pendingPresetInput();
    const defaults = initSchemaFormValues(det.inputs, override ?? undefined);
    fieldValues.set(defaults);
    rawJson.set(JSON.stringify(override ?? buildPayloadFromSchemaValues(det.inputs, defaults), null, 2));
    if (override) {
      pendingPresetInput.set(null);
    }
  });

  const handleWorkflowChange = (wfName: string | null) => {
    selectedPresetId.set(null);
    pendingPresetInput.set(null);
    chosenWorkflow.set(wfName);
    if (wfName) {
      void openWorkflow(wfName);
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
      getWorkflowDetail()?.name === preset.workflow
        ? getWorkflowDetail()!.inputs
        : getWorkflows().find((w) => w.name === preset.workflow)?.inputs ?? [];
    const filled = initSchemaFormValues(wfInputs, preset.input);
    fieldValues.set(filled);
    rawJson.set(JSON.stringify(preset.input ?? {}, null, 2));
    void openWorkflow(preset.workflow);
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
      await startWorkflowRun({
        workspaceId: getActiveWorkspaceId(),
        workflowName: wfName,
        input: payload,
        sessionId: sessionId().trim() || undefined,
        source: "studio",
        switchToSessions: true,
      });
      setNewRunModalOpen(false);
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
    getWorkflows().map((w) => ({
      value: w.name,
      title: w.description ? `${w.name} — ${w.description}` : w.name,
    }));

  const presetOptions = () =>
    getQuickRunPresets().map((p) => ({
      value: p.id,
      title: `${p.title} (${p.workflow})`,
    }));

  return (
    <ModalDialog
      open={isNewRunModalOpen()}
      testID="new-run-dialog"
      width={540}
      title={L("Start Workflow Run", "启动工作流运行")}
      description={L(
        "Pick a workflow and fill in its inputs to start an isolated run.",
        "选择工作流并填写输入参数，发起一次独立上下文运行。",
      )}
      onOpenChange={(open) => setNewRunModalOpen(open)}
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

        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
          <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
            {L("Input payload", "输入参数")}
          </Text>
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
              defaultsToggleTestID="new-run-defaults-toggle"
              resetKey={isNewRunModalOpen() ? chosenWorkflow() : null}
            />
          </Scroll>
        </If>

        {/* Secondary collapsible Advanced options (session_id) */}
        <Collapsible
          open={advancedOpen()}
          style={{ gap: 8 }}
          content={
            <Field
              label={L("Session Group ID (optional)", "会话分组 ID（可选）")}
              description={L("Leave empty to create a new session automatically.", "留空将自动新建会话分组。")}
            >
              <Input
                value={sessionId()}
                placeholder={L("e.g. ticket_8842", "例如 ticket_8842")}
                onChange={(val) => sessionId.set(val)}
              />
            </Field>
          }
        >
          <DisclosureButton
            testID="new-run-advanced-toggle"
            expanded={advancedOpen()}
            accessibilityLabel={L("Advanced options", "高级选项")}
            onPress={() => advancedOpen.set(!advancedOpen())}
            hoverStyle={{ opacity: 0.8 }}
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 6,
              alignSelf: "flex-start",
              paddingVertical: 2,
            }}
          >
            <Icon name={advancedOpen() ? "chevron-down" : "chevron"} size={13} tint={colors.faint} />
            <Text style={{ fontSize: 12.5, fontWeight: "500", color: colors.muted }}>
              {L("Advanced options", "高级选项")}
            </Text>
          </DisclosureButton>
        </Collapsible>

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
            <Button variant="ghost" label={L("Cancel", "取消")} onPress={() => setNewRunModalOpen(false)} />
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
