import { reduceMotion, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { InputFieldSchemaRow } from "../../lib/workflowDocument";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  Collapsible,
  colors,
  corner,
  DisclosureButton,
  duration,
  fill,
  Icon,
  IconButton,
  Input,
  SelectField,
  spring,
  springTiming,
  Switch,
} from "../../ui";
import { INPUT_TYPE_OPTIONS } from "./helpers";
import type { DiagnosticQuickFix, FieldDiagnosticSummary } from "../../lib/workflowDocument";
import { InlineFieldDiagnosticCallout } from "./inspector/InlineFieldDiagnosticCallout";

export interface WorkflowInputSchemaCardProps {
  open: boolean;
  onToggleOpen: () => void;
  inputRows: InputFieldSchemaRow[];
  enumDrafts: Record<number, string>;
  onCommitInputRows: (nextRows: InputFieldSchemaRow[]) => void;
  onSetEnumDrafts: (next: Record<number, string>) => void;
  onUpdateEnumDraft: (idx: number, val: string) => void;
  onScanInputs: () => void;
  onAddInputRow: () => void;
  fieldDiagnostic?: FieldDiagnosticSummary;
  onApplyQuickFix?: (fix: DiagnosticQuickFix) => void;
}

export function WorkflowInputSchemaCard(props: WorkflowInputSchemaCardProps) {
  return (
    <View
      style={{
        borderRadius: corner.field + 2,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.surface,
        overflow: "hidden",
      }}
    >
      <Collapsible
        open={props.open}
        content={
          <View
            style={{
              paddingHorizontal: 14,
              paddingBottom: 14,
              paddingTop: 10,
              borderTopWidth: 1,
              borderTopColor: cardEdge(),
              gap: 10,
            }}
          >
          <InlineFieldDiagnosticCallout
            summary={props.fieldDiagnostic}
            onApplyQuickFix={props.onApplyQuickFix}
            testIDPrefix="wf-diag-input-schema"
          />
          <If
            when={props.inputRows.length > 0}
            else={
              <Text style={{ fontSize: 13, color: colors.muted }}>
                {L(
                  'No explicit input schema yet. Click "Scan {{input.*}}" to import variables from prompts, or add fields manually.',
                  "暂未显式定义入参 Schema。点击「扫描 {{input.*}}」可自动提取提示词变量，或手动添加字段。",
                )}
              </Text>
            }
          >
            <Each of={props.inputRows} key={(_, i) => String(i)}>
              {(row, idx) => {
                const typeItems = () =>
                  row().preservedType
                    ? [
                        {
                          value: `__preserved__:${row().preservedType}`,
                          title: row().preservedType!,
                        },
                        ...INPUT_TYPE_OPTIONS,
                      ]
                    : INPUT_TYPE_OPTIONS;
                const selectedTypeValue = () =>
                  row().preservedType ? `__preserved__:${row().preservedType}` : row().type;

                return (
                  <View
                    style={{
                      padding: 10,
                      borderRadius: corner.item,
                      borderCurve: "continuous",
                      backgroundColor: colors.inset,
                      gap: 8,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <View style={{ flex: 1, minWidth: 90 }}>
                        <Input
                          testID={`wf-input-name-${idx()}`}
                          value={row().name}
                          placeholder="field_key"
                          onChange={(val) => {
                            const next = props.inputRows.map((r, i) =>
                              i === idx() ? { ...r, name: val } : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                      <View style={{ flex: 1, minWidth: 90 }}>
                        <Input
                          testID={`wf-input-title-${idx()}`}
                          value={row().title}
                          placeholder={L("Display title", "显示名称")}
                          onChange={(val) => {
                            const next = props.inputRows.map((r, i) =>
                              i === idx() ? { ...r, title: val } : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                      <IconButton
                        icon="trash"
                        size="sm"
                        label={L("Remove field", "删除参数")}
                        onPress={() => {
                          const next = props.inputRows.filter((_, i) => i !== idx());
                          const nextDrafts: Record<number, string> = {};
                          next.forEach((r, i) => {
                            nextDrafts[i] = r.enumValues.join(", ");
                          });
                          props.onSetEnumDrafts(nextDrafts);
                          props.onCommitInputRows(next);
                        }}
                      />
                    </View>

                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 10,
                        flexWrap: "wrap",
                      }}
                    >
                      <View style={{ width: 118 }}>
                        <SelectField
                          testID={`wf-input-type-${idx()}`}
                          value={selectedTypeValue()}
                          items={typeItems()}
                          onChange={(val) => {
                            if (!val || val.startsWith("__preserved__:")) return;
                            const next = props.inputRows.map((r, i) =>
                              i === idx()
                                ? {
                                    ...r,
                                    type: val as InputFieldSchemaRow["type"],
                                    preservedType: undefined,
                                    typeExplicitlySet: true,
                                  }
                                : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Text style={{ fontSize: 12, color: colors.muted }}>{L("Req", "必填")}</Text>
                        <Switch
                          testID={`wf-input-required-${idx()}`}
                          checked={row().required}
                          label={L("Required", "必填")}
                          onChange={(checked) => {
                            const next = props.inputRows.map((r, i) =>
                              i === idx() ? { ...r, required: checked } : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Text style={{ fontSize: 12, color: colors.muted }}>
                          {L("Secret", "凭据")}
                        </Text>
                        <Switch
                          testID={`wf-input-secret-${idx()}`}
                          checked={Boolean(row().secret)}
                          label={L("Secret (x-secret)", "凭据 (x-secret)")}
                          onChange={(checked) => {
                            const next = props.inputRows.map((r, i) =>
                              i === idx() ? { ...r, secret: checked } : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                    </View>

                    <If when={Boolean(row().preservedType)}>
                      <Text style={{ fontSize: 11.5, color: colors.faint }}>
                        {L(
                          `Preserving structured \`${row().preservedType}\` schema; edit full structure in Source or choose a scalar type above to replace.`,
                          `保留结构化 \`${row().preservedType}\` 定义；可在源码中编辑嵌套结构，或切换上方标量类型覆盖。`,
                        )}
                      </Text>
                    </If>

                    <View style={{ flexDirection: "row", gap: 8 }}>
                      <View style={{ flex: 1, minWidth: 0 }}>
                        <Input
                          value={row().defaultValue}
                          placeholder={L("Default value", "默认值")}
                          onChange={(val) => {
                            const next = props.inputRows.map((r, i) =>
                              i === idx() ? { ...r, defaultValue: val } : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                      <View style={{ flex: 1, minWidth: 0 }}>
                        <Input
                          value={props.enumDrafts[idx()] ?? row().enumValues.join(", ")}
                          placeholder={L("Enum options (a, b, c)", "枚举选项（逗号分隔）")}
                          onChange={(val) => {
                            props.onUpdateEnumDraft(idx(), val);
                            const parsedEnums = val
                              .split(",")
                              .map((s) => s.trim())
                              .filter(Boolean);
                            const next = props.inputRows.map((r, i) =>
                              i === idx() ? { ...r, enumValues: parsedEnums } : r,
                            );
                            props.onCommitInputRows(next);
                          }}
                        />
                      </View>
                    </View>
                  </View>
                );
              }}
            </Each>
          </If>
        </View>
        }
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 14,
            paddingVertical: 10,
          }}
        >
          <DisclosureButton
            testID="wf-inputs-toggle"
            expanded={props.open}
            accessibilityLabel={L("Input schema", "输入参数定义")}
            onPress={() => props.onToggleOpen()}
            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
            style={{
              flex: 1,
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingVertical: 2,
              borderRadius: corner.icon,
            }}
          >
            <Icon name="braces" size={15} tint={colors.muted} />
            <Text style={{ fontSize: 13.5, fontWeight: "600", color: colors.text }}>
              {L("Input schema", "输入参数定义")}
            </Text>
            <Badge size="sm" variant="neutral" label={`${props.inputRows.length}`} />
            <View
              style={{
                transform: [{ rotate: props.open ? "90deg" : "0deg" }],
                transitionProperty: reduceMotion() ? "none" : "transform",
                transitionDuration: reduceMotion() ? 0 : duration.settle,
                transitionTimingFunction: reduceMotion()
                  ? "ease-out"
                  : springTiming(spring.control),
              }}
            >
              <Icon name="chevron" size={14} tint={colors.faint} />
            </View>
          </DisclosureButton>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <Button
              size="sm"
              variant="ghost"
              icon="sparkles"
              label={L("Scan {{input.*}}", "扫描 {{input.*}}")}
              testID="wf-scan-inputs-btn"
              onPress={() => props.onScanInputs()}
            />
            <Button
              size="sm"
              variant="outline"
              icon="plus"
              label={L("Add field", "添加参数")}
              testID="wf-add-input-field-btn"
              onPress={() => props.onAddInputRow()}
            />
          </View>
        </View>
      </Collapsible>
    </View>
  );
}
