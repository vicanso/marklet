import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  Button,
  colors,
  Field,
  Input,
  ModalDialog,
  Switch,
} from "../../ui";

export interface WorkflowDialogsProps {
  templateModalOpen: boolean;
  onTemplateOpenChange: (open: boolean) => void;
  templateName: string;
  onChangeTemplateName: (val: string) => void;
  templateDesc: string;
  onChangeTemplateDesc: (val: string) => void;
  onSaveCustomTemplate: () => void;

  presetModalOpen: boolean;
  onPresetOpenChange: (open: boolean) => void;
  presetTitle: string;
  onChangePresetTitle: (val: string) => void;
  presetPinned: boolean;
  onChangePresetPinned: (val: boolean) => void;
  onSavePreset: () => void;
}

export function WorkflowDialogs(props: WorkflowDialogsProps) {
  return (
    <>
      {/* Save as Custom Template Modal */}
      <ModalDialog
        open={props.templateModalOpen}
        testID="save-template-dialog"
        width={460}
        title={L("Save as Custom Template", "保存为自定义模板")}
        description={L(
          "Reuse this workflow structure when creating new workflows.",
          "保存当前工作流骨架，新建工作流时可直接复用。",
        )}
        onOpenChange={props.onTemplateOpenChange}
      >
        <View style={{ gap: 14 }}>
          <Field label={L("Template Name", "模板名称")} required>
            <Input
              testID="template-name-input"
              value={props.templateName}
              placeholder={L("e.g. Support Triage Pipeline", "例如：工单分类流水线")}
              onChange={props.onChangeTemplateName}
              onSubmit={props.onSaveCustomTemplate}
            />
          </Field>
          <Field label={L("Description (optional)", "模板说明（可选）")}>
            <Input
              testID="template-desc-input"
              value={props.templateDesc}
              placeholder={L("Short note on when to use this template", "简短说明适用场景")}
              onChange={props.onChangeTemplateDesc}
              onSubmit={props.onSaveCustomTemplate}
            />
          </Field>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => props.onTemplateOpenChange(false)}
            />
            <Button
              variant="primary"
              label={L("Save template", "保存模板")}
              testID="save-template-submit-btn"
              disabled={!props.templateName.trim()}
              onPress={props.onSaveCustomTemplate}
            />
          </View>
        </View>
      </ModalDialog>

      {/* Save as Quick-Run Preset Modal */}
      <ModalDialog
        open={props.presetModalOpen}
        testID="save-preset-dialog"
        width={440}
        title={L("Save Quick-Run Preset", "保存快捷运行预设")}
        description={L(
          "Launch this workflow with your current test inputs in 1 click.",
          "保存当前调试参数，在侧栏或命令面板中一键触发运行。",
        )}
        onOpenChange={props.onPresetOpenChange}
      >
        <View style={{ gap: 14 }}>
          <Field label={L("Preset Title", "预设名称")} required>
            <Input
              testID="preset-title-input"
              value={props.presetTitle}
              placeholder={L("e.g. Refund Demo ORD-2026001", "例如：售后退款演示")}
              onChange={props.onChangePresetTitle}
              onSubmit={props.onSavePreset}
            />
          </Field>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
            }}
          >
            <Text style={{ fontSize: 13.5, color: colors.text }}>
              {L("Pin to Sidebar Quick Runs", "固定到侧栏「快捷运行」")}
            </Text>
            <Switch
              testID="preset-pinned-switch"
              checked={props.presetPinned}
              label={L("Pin to Sidebar", "固定到侧栏")}
              onChange={props.onChangePresetPinned}
            />
          </View>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => props.onPresetOpenChange(false)}
            />
            <Button
              variant="primary"
              label={L("Save preset", "保存预设")}
              testID="save-preset-submit-btn"
              disabled={!props.presetTitle.trim()}
              onPress={props.onSavePreset}
            />
          </View>
        </View>
      </ModalDialog>
    </>
  );
}
