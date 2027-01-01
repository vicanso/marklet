import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { upsertQuickRunPreset, type QuickRunPreset } from "../lib/preferences";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { InferredInputField } from "../store/types";
import {
  Button,
  colors,
  Field,
  Input,
  ModalDialog,
  pushToast,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../ui";

export interface QuickRunPresetDialogProps {
  open: boolean;
  initial?: QuickRunPreset | null;
  onOpenChange: (open: boolean) => void;
  onSaved?: (preset: QuickRunPreset) => void;
}

function buildDefaultsForInputs(
  inputs: InferredInputField[],
  existing?: Record<string, unknown>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const f of inputs) {
    if (existing && existing[f.name] !== undefined && existing[f.name] !== null) {
      out[f.name] =
        typeof existing[f.name] === "string"
          ? (existing[f.name] as string)
          : JSON.stringify(existing[f.name]);
    } else if (f.default_value !== undefined && f.default_value !== null) {
      out[f.name] = String(f.default_value);
    } else if (f.field_type === "boolean") {
      out[f.name] = "false";
    } else if (f.enum_values.length > 0) {
      out[f.name] = f.enum_values[0];
    } else {
      out[f.name] = "";
    }
  }
  return out;
}

function coerceFormPayload(
  fields: InferredInputField[],
  values: Record<string, string>,
): Record<string, unknown> {
  const fieldByName = new Map(fields.map((f) => [f.name, f]));
  const payload: Record<string, unknown> = {};
  for (const [k, raw] of Object.entries(values)) {
    const def = fieldByName.get(k);
    if (def?.field_type === "boolean") {
      payload[k] = raw === "true";
    } else if (def?.field_type === "integer" || def?.field_type === "number") {
      const n = Number(raw);
      payload[k] = raw.trim() !== "" && Number.isFinite(n) ? n : raw;
    } else {
      payload[k] = raw;
    }
  }
  return payload;
}

export function QuickRunPresetDialog(props: QuickRunPresetDialogProps) {
  const store = useWorkbenchStore();
  const title = signal("");
  const chosenWorkflow = signal<string | null>(null);
  const mode = signal<"form" | "json">("form");
  const fieldValues = signal<Record<string, string>>({});
  const rawJson = signal("{}");
  const pinned = signal(true);
  const errorMsg = signal<string | null>(null);

  const selectedWorkflowSummary = () =>
    store.workflows.items().find((w) => w.name === chosenWorkflow()) ?? null;

  const inputs = (): InferredInputField[] => selectedWorkflowSummary()?.inputs ?? [];

  effect(() => {
    if (!props.open) return;
    errorMsg.set(null);
    mode.set("form");
    const init = props.initial ?? null;
    const list = store.workflows.items();

    if (init) {
      title.set(init.title);
      chosenWorkflow.set(init.workflow);
      pinned.set(init.pinned);
      const wf = list.find((w) => w.name === init.workflow);
      const defs = buildDefaultsForInputs(wf?.inputs ?? [], init.input);
      fieldValues.set(defs);
      rawJson.set(JSON.stringify(init.input ?? {}, null, 2));
    } else {
      const defaultWf = list[0] ?? null;
      title.set("");
      chosenWorkflow.set(defaultWf?.name ?? null);
      pinned.set(true);
      const defs = buildDefaultsForInputs(defaultWf?.inputs ?? []);
      fieldValues.set(defs);
      rawJson.set(JSON.stringify(coerceFormPayload(defaultWf?.inputs ?? [], defs), null, 2));
    }
  });

  const handleWorkflowChange = (wfName: string | null) => {
    chosenWorkflow.set(wfName);
    const wf = store.workflows.items().find((w) => w.name === wfName);
    const defs = buildDefaultsForInputs(wf?.inputs ?? []);
    fieldValues.set(defs);
    rawJson.set(JSON.stringify(coerceFormPayload(wf?.inputs ?? [], defs), null, 2));
  };

  const handleSave = () => {
    errorMsg.set(null);
    const trimmedTitle = title().trim();
    const wfName = chosenWorkflow();
    if (!trimmedTitle) {
      errorMsg.set(L("Preset title is required.", "请输入快捷运行名称。"));
      return;
    }
    if (!wfName) {
      errorMsg.set(L("Please select a workflow.", "请选择一个工作流。"));
      return;
    }

    let payload: Record<string, unknown>;
    if (mode() === "json") {
      try {
        const parsed = JSON.parse(rawJson());
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          errorMsg.set(L("Input JSON must be an object.", "输入 JSON 必须是对象格式。"));
          return;
        }
        payload = parsed as Record<string, unknown>;
      } catch (err) {
        errorMsg.set(
          L(
            `Invalid JSON: ${err instanceof Error ? err.message : String(err)}`,
            `JSON 格式无效：${err instanceof Error ? err.message : String(err)}`,
          ),
        );
        return;
      }
    } else {
      payload = coerceFormPayload(inputs(), fieldValues());
    }

    const saved = upsertQuickRunPreset({
      id: props.initial?.id,
      title: trimmedTitle,
      workflow: wfName,
      workspace: props.initial?.workspace ?? (store.workspaces.activeWorkspaceId() || undefined),
      input: payload,
      pinned: pinned(),
      useClipboard: props.initial?.useClipboard,
    });
    pushToast({
      title: props.initial
        ? L(`Updated preset "${saved.title}"`, `已更新快捷预设「${saved.title}」`)
        : L(`Saved preset "${saved.title}"`, `已保存快捷预设「${saved.title}」`),
      tone: "success",
      timeoutMs: 2500,
    });
    props.onSaved?.(saved);
    props.onOpenChange(false);
  };

  const workflowOptions = () =>
    store.workflows.items().map((w) => ({
      value: w.name,
      title: w.description ? `${w.name} — ${w.description}` : w.name,
    }));

  return (
    <ModalDialog
      open={props.open}
      testID="quick-run-preset-dialog"
      width={520}
      title={
        props.initial
          ? L("Edit Quick-Run Preset", "编辑快捷运行预设")
          : L("New Quick-Run Preset", "新建快捷运行预设")
      }
      description={L(
        "Save reusable workflow inputs for 1-click launch from the sidebar and ⌘K.",
        "保存常用的工作流与输入参数，在侧栏和 ⌘K 命令面板中一键启动。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <Field label={L("Preset Title", "预设名称")} required>
          <Input
            testID="preset-title-input"
            value={title()}
            placeholder={L("e.g. Refund Order Check", "例如：售后退款快速核查")}
            onChange={(val) => title.set(val)}
          />
        </Field>

        <Field label={L("Workflow", "工作流")} required>
          <SelectField
            testID="preset-workflow-select"
            value={chosenWorkflow()}
            items={workflowOptions()}
            searchable={workflowOptions().length > 5}
            placeholder={L("Select workflow…", "选择工作流…")}
            onChange={(val) => handleWorkflowChange(val)}
          />
        </Field>

        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
          <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
            {L("Preset Input", "预设输入参数")}
          </Text>
          <Segmented
            size="small"
            value={mode()}
            options={[
              { value: "form", label: L("Form", "表单") },
              { value: "json", label: L("Raw JSON", "原始 JSON") },
            ]}
            onChange={(nextMode) => {
              if (nextMode === "json") {
                rawJson.set(JSON.stringify(coerceFormPayload(inputs(), fieldValues()), null, 2));
              } else {
                try {
                  const parsed = JSON.parse(rawJson()) as Record<string, unknown>;
                  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
                    fieldValues.set(buildDefaultsForInputs(inputs(), parsed));
                  }
                } catch {
                  // keep current form values if JSON was incomplete
                }
              }
              mode.set(nextMode);
            }}
          />
        </View>

        <If
          when={mode() === "form"}
          else={
            <Textarea
              value={rawJson()}
              monospace
              minHeight={110}
              placeholder='{"order_id": "ORD-2026001"}'
              onChange={(val) => rawJson.set(val)}
            />
          }
        >
          <Scroll style={{ maxHeight: 200 }}>
            <View style={{ gap: 10 }}>
              <If when={inputs().length === 0}>
                <Text style={{ fontSize: 13, color: colors.muted }}>
                  {L(
                    "No declared input fields; switch to Raw JSON if passing custom arguments.",
                    "该工作流未声明输入字段；如需自定义参数可切换到原始 JSON。",
                  )}
                </Text>
              </If>
              <Each of={inputs()} key={(f) => f.name}>
                {(field) => (
                  <If
                    when={field().field_type === "boolean"}
                    else={
                      <Field
                        label={field().title || field().name}
                        required={field().required}
                        description={field().description ?? undefined}
                      >
                        <If
                          when={field().enum_values.length > 0}
                          else={
                            <Input
                              value={fieldValues()[field().name] ?? ""}
                              placeholder={field().name}
                              onChange={(val) =>
                                fieldValues.update((prev) => ({ ...prev, [field().name]: val }))
                              }
                            />
                          }
                        >
                          <SelectField
                            value={fieldValues()[field().name] || null}
                            items={field().enum_values.map((v) => ({ value: v, title: v }))}
                            placeholder={L("Select value…", "请选择…")}
                            onChange={(val) =>
                              fieldValues.update((prev) => ({ ...prev, [field().name]: val ?? "" }))
                            }
                          />
                        </If>
                      </Field>
                    }
                  >
                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        justifyContent: "space-between",
                        paddingVertical: 4,
                        gap: 12,
                      }}
                    >
                      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                        <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                          {field().title || field().name}
                        </Text>
                        <If when={Boolean(field().description)}>
                          <Text style={{ fontSize: 12, color: colors.faint }}>
                            {field().description!}
                          </Text>
                        </If>
                      </View>
                      <Switch
                        checked={fieldValues()[field().name] === "true"}
                        onChange={(checked) =>
                          fieldValues.update((prev) => ({
                            ...prev,
                            [field().name]: checked ? "true" : "false",
                          }))
                        }
                      />
                    </View>
                  </If>
                )}
              </Each>
            </View>
          </Scroll>
        </If>

        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingVertical: 2,
          }}
        >
          <View style={{ flex: 1, paddingRight: 12, gap: 2 }}>
            <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
              {L("Pin to Sidebar & ⌘K", "固定到侧栏与 ⌘K")}
            </Text>
            <Text style={{ fontSize: 12, color: colors.muted }}>
              {L(
                "Show in Sidebar Quick Runs for single-click execution.",
                "在侧栏「快捷运行」分组中展示，支持一键发起运行。",
              )}
            </Text>
          </View>
          <Switch
            testID="preset-pinned-switch"
            checked={pinned()}
            onChange={(val) => pinned.set(val)}
          />
        </View>

        <If when={Boolean(errorMsg())}>
          <Text style={{ fontSize: 12.5, color: colors.danger }}>{errorMsg()!}</Text>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8, paddingTop: 2 }}>
          <Button variant="ghost" label={L("Cancel", "取消")} onPress={() => props.onOpenChange(false)} />
          <Button
            variant="primary"
            icon="pin"
            label={L("Save Preset", "保存预设")}
            testID="preset-save-btn"
            onPress={handleSave}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
