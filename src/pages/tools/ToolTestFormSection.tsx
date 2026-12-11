import { Text, View } from "nsh";
import { SecretRefInput } from "../../components/SecretRefInput";
import { L } from "../../lib/i18n";
import type { ToolTestResult } from "../../store/types";
import {
  alpha,
  Button,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  DisclosureButton,
  Field,
  Icon,
  Input,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../../ui";
import type { ToolSchemaField } from "./toolRegistryUtils";
import { ToolTestResultPanel } from "./ToolTestResultPanel";

export function ToolTestFormSection(props: {
  toolName: string;
  parameters: unknown;
  schemaFields: ToolSchemaField[];
  testInputMode: "form" | "json";
  showRawSchema: boolean;
  testFormValues: Record<string, string>;
  testArgsJson: string;
  testResult: ToolTestResult | null;
  testing: boolean;
  onSwitchTestInputMode: (mode: "form" | "json", schema: unknown) => void;
  onToggleRawSchema: () => void;
  onTestFormValueChange: (key: string, val: string) => void;
  onTestArgsJsonChange: (val: string) => void;
  onRunTest: (toolName: string, schema: unknown) => void;
}) {
  return (
    <View
      style={{
        marginTop: 4,
        padding: 12,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.025),
        gap: 12,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <Segmented
          size="small"
          value={props.testInputMode}
          options={[
            { value: "form", label: L("Form", "表单") },
            { value: "json", label: "JSON" },
          ]}
          onChange={(nextMode) => props.onSwitchTestInputMode(nextMode, props.parameters)}
        />

        <DisclosureButton
          expanded={props.showRawSchema}
          testID="toggle-tool-schema-btn"
          accessibilityLabel={props.showRawSchema ? L("Hide Schema", "收起 Schema") : L("JSON Schema", "查看 Schema")}
          onPress={props.onToggleRawSchema}
          hoverStyle={{ opacity: 0.8 }}
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 4,
            paddingVertical: 2,
            borderRadius: corner.icon,
          }}
        >
          <>
            <Icon
              name={props.showRawSchema ? "chevron-down" : "chevron"}
              size={12}
              tint={colors.faint}
            />
            <Text style={{ fontSize: 12, color: colors.muted }}>
              {props.showRawSchema ? L("Hide Schema", "收起 Schema") : L("JSON Schema", "查看 Schema")}
            </Text>
          </>
        </DisclosureButton>
      </View>

      <If when={props.showRawSchema}>
        <CodeBlock text={JSON.stringify(props.parameters ?? {}, null, 2)} />
      </If>

      <If
        when={props.testInputMode === "form"}
        else={
          <Textarea
            monospace
            minHeight={76}
            value={props.testArgsJson}
            onChange={props.onTestArgsJsonChange}
          />
        }
      >
        <View style={{ gap: 10 }}>
          <If when={props.schemaFields.length === 0}>
            <Text style={{ fontSize: 12.5, color: colors.muted }}>
              {L("This tool takes no parameters.", "此工具无需传入参数。")}
            </Text>
          </If>
          <Each of={props.schemaFields} key={(f) => f.name}>
            {(field) => (
              <If
                when={field().type === "boolean"}
                else={
                  <Field
                    label={field().name}
                    required={field().required}
                    description={field().description}
                  >
                    <If
                      when={field().enumValues.length > 0}
                      else={
                        <If
                          when={Boolean(field().secret)}
                          else={
                            <Input
                              value={props.testFormValues[field().name] ?? ""}
                              placeholder={
                                field().type === "array"
                                  ? '["item1", "item2"]'
                                  : field().type === "object"
                                    ? '{"key": "value"}'
                                    : field().type === "any"
                                      ? L("string or JSON", "文本或 JSON")
                                      : field().type
                              }
                              onChange={(val) => props.onTestFormValueChange(field().name, val)}
                            />
                          }
                        >
                          <SecretRefInput
                            testID={`tool-test-field-${field().name}`}
                            value={props.testFormValues[field().name] ?? ""}
                            placeholder={L("${SECRET_KEY} or literal", "${凭据名} 或直接输入")}
                            onChange={(val) => props.onTestFormValueChange(field().name, val)}
                          />
                        </If>
                      }
                    >
                      <SelectField
                        value={props.testFormValues[field().name] || null}
                        items={field().enumValues.map((v) => ({ value: v, title: v }))}
                        onChange={(val) => props.onTestFormValueChange(field().name, val ?? "")}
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
                    gap: 10,
                  }}
                >
                  <View style={{ flex: 1, minWidth: 0 }}>
                    <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                      {field().name}
                    </Text>
                    <If when={Boolean(field().description)}>
                      <Text style={{ fontSize: 12, color: colors.faint }}>
                        {field().description!}
                      </Text>
                    </If>
                  </View>
                  <Switch
                    checked={props.testFormValues[field().name] === "true"}
                    onChange={(checked) =>
                      props.onTestFormValueChange(field().name, checked ? "true" : "false")
                    }
                  />
                </View>
              </If>
            )}
          </Each>
        </View>
      </If>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Button
          size="sm"
          variant="primary"
          icon="play"
          label={L("Execute", "调试执行")}
          loading={props.testing}
          testID="execute-tool-test-btn"
          onPress={() => props.onRunTest(props.toolName, props.parameters)}
        />
      </View>

      <If when={Boolean(props.testResult)}>
        <ToolTestResultPanel result={props.testResult!} />
      </If>
    </View>
  );
}
