import { Scroll, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  type CustomWorkflowTemplate,
  getCustomTemplates,
  removeCustomTemplate,
} from "../../lib/preferences";
import { modelReadinessSuffix } from "../../lib/workflowI18n";
import { isChatModel, isModelReady } from "../../lib/workflowSerializer";
import {
  BUILTIN_WORKFLOW_TEMPLATES,
  type WorkflowTemplateId,
} from "../../lib/workflowTemplates";
import { getConnections, getModels, getSecrets } from "../../store/appStore";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  fill,
  Icon,
  IconButton,
  Input,
  ModalDialog,
  SelectField,
  Switch,
  tints,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";
import { DataQaWizardSection } from "./DataQaWizardSection";

export interface WorkflowDialogsProps {
  createModalOpen: boolean;
  onCreateOpenChange: (open: boolean) => void;
  newWorkflowName: string;
  onChangeNewWorkflowName: (val: string) => void;
  newWorkflowModel: string;
  onChangeNewWorkflowModel: (val: string) => void;
  newWorkflowTemplate: WorkflowTemplateId;
  onChangeNewWorkflowTemplate: (val: WorkflowTemplateId) => void;
  selectedCustomTemplateId: string | null;
  onChangeSelectedCustomTemplateId: (id: string | null) => void;
  wizardSqlConnections: string[];
  wizardTablesByConn: Record<string, string[]>;
  wizardKnowledgeConnections: string[];
  onToggleWizardSqlConnection: (connName: string, checked: boolean) => void;
  onToggleWizardSqlTable: (connName: string, tableName: string, checked: boolean) => void;
  onToggleWizardKnowledgeConnection: (connName: string, checked: boolean) => void;
  onCreateWorkflow: () => void;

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
  const newWorkflowModelOptions = () => {
    const secs = getSecrets();
    const list = getModels()
      .filter(isChatModel)
      .map((m) => {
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

  const sqlConnections = () => getConnections().filter((c) => c.kind === "sql");
  const knowledgeConnections = () => getConnections().filter((c) => c.kind === "knowledge");

  const selectedBuiltinSummary = () => {
    const desc = BUILTIN_WORKFLOW_TEMPLATES.find((t) => t.id === props.newWorkflowTemplate);
    if (!desc) return "";
    return L(desc.summaryEn, desc.summaryZh);
  };

  return (
    <>
      {/* New Workflow Modal */}
      <ModalDialog
        open={props.createModalOpen}
        testID="new-workflow-dialog"
        width={580}
        title={L("New Markdown Workflow", "新建 Markdown 工作流")}
        description={L(
          "Creates a declarative workflow file under workflows/.",
          "在 workflows/ 目录下创建声明式工作流文件。",
        )}
        onOpenChange={props.onCreateOpenChange}
      >
        <View style={{ gap: 14 }}>
          <Scroll style={{ maxHeight: 490 }}>
            <View style={{ gap: 14, paddingRight: 4 }}>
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
                  value={props.newWorkflowName}
                  placeholder={L("e.g. billing_inquiry", "例如 billing_inquiry")}
                  onChange={props.onChangeNewWorkflowName}
                  onSubmit={props.onCreateWorkflow}
                />
              </Field>

              <Field
                label={L("Default Model", "默认模型")}
                description={L(
                  "Defaults to a ready chat model so the workflow can run immediately.",
                  "默认选中已就绪对话模型，创建后即可直接调试运行。",
                )}
              >
                <SelectField
                  testID="new-wf-model-select"
                  value={props.newWorkflowModel}
                  items={newWorkflowModelOptions()}
                  placeholder={L("Select model", "选择模型")}
                  onChange={(val) => {
                    if (val) props.onChangeNewWorkflowModel(val);
                  }}
                />
              </Field>

              <Field
                label={L("Built-in Template", "内置起始模板")}
                description={selectedBuiltinSummary()}
              >
                <ToggleChipGroup>
                  <Each of={BUILTIN_WORKFLOW_TEMPLATES} key={(t) => t.id}>
                    {(tpl) => (
                      <ToggleChip
                        testID={`wf-template-${tpl().id}`}
                        pressed={!props.selectedCustomTemplateId && props.newWorkflowTemplate === tpl().id}
                        label={L(tpl().titleEn, tpl().titleZh)}
                        onChange={() => {
                          props.onChangeNewWorkflowTemplate(tpl().id);
                          props.onChangeSelectedCustomTemplateId(null);
                        }}
                      />
                    )}
                  </Each>
                </ToggleChipGroup>
              </Field>

              <If when={!props.selectedCustomTemplateId && props.newWorkflowTemplate === "data_qa_assistant"}>
                <DataQaWizardSection
                  sqlConnections={sqlConnections()}
                  knowledgeConnections={knowledgeConnections()}
                  selectedSqlConnections={props.wizardSqlConnections}
                  selectedTablesByConn={props.wizardTablesByConn}
                  selectedKnowledgeConnections={props.wizardKnowledgeConnections}
                  onToggleSqlConnection={props.onToggleWizardSqlConnection}
                  onToggleSqlTable={props.onToggleWizardSqlTable}
                  onToggleKnowledgeConnection={props.onToggleWizardKnowledgeConnection}
                />
              </If>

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
                    const selected = () => props.selectedCustomTemplateId === tpl().id;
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
                            props.onChangeSelectedCustomTemplateId(
                              selected() ? null : tpl().id,
                            )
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
                            if (selected()) props.onChangeSelectedCustomTemplateId(null);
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
            </View>
          </Scroll>

          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => props.onCreateOpenChange(false)}
            />
            <Button
              variant="primary"
              label={L("Create", "创建")}
              testID="create-workflow-submit-btn"
              onPress={props.onCreateWorkflow}
            />
          </View>
        </View>
      </ModalDialog>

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
