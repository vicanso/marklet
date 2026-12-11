import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  alpha,
  Button,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  Field,
  IconButton,
  Input,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../../ui";

export type ToolParamType =
  | "string"
  | "integer"
  | "number"
  | "boolean"
  | "array"
  | "object"
  | "any";

export type ToolArrayItemType =
  | "string"
  | "integer"
  | "number"
  | "boolean"
  | "object"
  | "any";

export interface ParamRow {
  id: number;
  name: string;
  type: ToolParamType;
  itemType: ToolArrayItemType;
  description: string;
  required: boolean;
  secret?: boolean;
  extraSchema?: Record<string, unknown>;
}

const PARAM_TYPES: Array<{ value: ToolParamType; title: string }> = [
  { value: "string", title: "string" },
  { value: "integer", title: "integer" },
  { value: "number", title: "number" },
  { value: "boolean", title: "boolean" },
  { value: "array", title: "array" },
  { value: "object", title: "object" },
  { value: "any", title: "any" },
];

const ARRAY_ITEM_TYPES: Array<{ value: ToolArrayItemType; title: string }> = [
  { value: "string", title: "string" },
  { value: "integer", title: "integer" },
  { value: "number", title: "number" },
  { value: "boolean", title: "boolean" },
  { value: "object", title: "object" },
  { value: "any", title: "any" },
];

const SCALAR_PARAM_TYPES = new Set<ToolParamType>([
  "string",
  "integer",
  "number",
  "boolean",
  "array",
  "object",
]);

const SIMPLE_ARRAY_ITEM_TYPES = new Set<ToolArrayItemType>([
  "string",
  "integer",
  "number",
  "boolean",
  "object",
]);

let nextRowId = 1;

export function allocateParamRow(overrides?: Partial<Omit<ParamRow, "id">>): ParamRow {
  return {
    id: nextRowId++,
    name: "",
    type: "string",
    itemType: "string",
    description: "",
    required: true,
    ...overrides,
  };
}

export function schemaRequiresJsonMode(schema: Record<string, unknown> | undefined): boolean {
  if (!schema || typeof schema !== "object") return false;
  if (schema.oneOf !== undefined || schema.anyOf !== undefined || schema.allOf !== undefined) {
    return true;
  }
  const props =
    schema.properties && typeof schema.properties === "object"
      ? (schema.properties as Record<string, Record<string, unknown>>)
      : null;
  if (!props) return false;
  return Object.values(props).some((def) => Boolean(def && typeof def === "object" && Array.isArray(def.type)));
}

export function rowsFromSchema(schema: Record<string, unknown> | undefined): ParamRow[] {
  const props =
    schema && typeof schema.properties === "object" && schema.properties
      ? (schema.properties as Record<string, Record<string, unknown>>)
      : {};
  const requiredSet = new Set(
    Array.isArray(schema?.required) ? schema!.required.filter((x): x is string => typeof x === "string") : [],
  );
  return Object.entries(props).map(([name, rawDef]) => {
    const def =
      rawDef && typeof rawDef === "object" && !Array.isArray(rawDef)
        ? (rawDef as Record<string, unknown>)
        : {};
    const rawType = typeof def.type === "string" ? def.type : undefined;
    const type: ToolParamType =
      rawType && SCALAR_PARAM_TYPES.has(rawType as ToolParamType)
        ? (rawType as ToolParamType)
        : "any";

    let itemType: ToolArrayItemType = "string";
    let hasSimpleItems = false;
    if (type === "array") {
      if (def.items === undefined) {
        itemType = "any";
      } else if (def.items && typeof def.items === "object" && !Array.isArray(def.items)) {
        const itemObj = def.items as Record<string, unknown>;
        const itemKeys = Object.keys(itemObj);
        if (
          itemKeys.length === 1 &&
          itemKeys[0] === "type" &&
          typeof itemObj.type === "string" &&
          SIMPLE_ARRAY_ITEM_TYPES.has(itemObj.type as ToolArrayItemType)
        ) {
          itemType = itemObj.type as ToolArrayItemType;
          hasSimpleItems = true;
        } else {
          itemType = "any";
        }
      } else {
        itemType = "any";
      }
    }

    const extraSchema: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(def)) {
      if (k === "type" || k === "description" || k === "x-secret") continue;
      if (type === "array" && hasSimpleItems && k === "items") continue;
      extraSchema[k] = v;
    }

    return {
      id: nextRowId++,
      name,
      type,
      itemType,
      description: typeof def.description === "string" ? def.description : "",
      required: requiredSet.has(name),
      secret: def["x-secret"] === true,
      ...(Object.keys(extraSchema).length > 0 ? { extraSchema } : {}),
    };
  });
}

export function rowsToSchema(
  rows: ParamRow[],
  baseSchema?: Record<string, unknown> | null,
): Record<string, unknown> {
  const properties: Record<string, unknown> = {};
  const required: string[] = [];
  for (const row of rows) {
    const key = row.name.trim();
    if (!key) continue;
    const entry: Record<string, unknown> = { ...(row.extraSchema ?? {}) };
    if (row.type !== "any") {
      entry.type = row.type;
    } else {
      delete entry.type;
    }
    if (row.type === "array") {
      if (row.extraSchema?.items === undefined) {
        if (row.itemType !== "any") {
          entry.items = { type: row.itemType };
        } else {
          delete entry.items;
        }
      }
    } else {
      delete entry.items;
    }
    if (row.description.trim()) {
      entry.description = row.description.trim();
    } else {
      delete entry.description;
    }
    if (row.type === "string" && row.secret) {
      entry["x-secret"] = true;
    } else {
      delete entry["x-secret"];
    }
    properties[key] = entry;
    if (row.required) {
      required.push(key);
    }
  }

  const baseRest: Record<string, unknown> = {};
  if (baseSchema && typeof baseSchema === "object" && !Array.isArray(baseSchema)) {
    for (const [k, v] of Object.entries(baseSchema)) {
      if (k === "type" || k === "properties" || k === "required") continue;
      baseRest[k] = v;
    }
  }
  if (!("additionalProperties" in baseRest)) {
    baseRest.additionalProperties = false;
  }

  const out: Record<string, unknown> = {
    ...baseRest,
    type: "object",
    properties,
  };
  if (required.length > 0) {
    out.required = required;
  }
  return out;
}

export function ToolSchemaBuilderSection(props: {
  paramMode: "form" | "json";
  hasExplicitParams: boolean;
  params: ParamRow[];
  schemaText: string;
  outputSchemaText: string;
  missingTemplateParamsCount: number;
  inferredParamsJson: string;
  onSwitchParamMode: (mode: "form" | "json") => void;
  onSyncTemplateParams: () => void;
  onSchemaTextChange: (val: string) => void;
  onUpdateParamRow: (id: number, patch: Partial<ParamRow>) => void;
  onRemoveParamRow: (id: number) => void;
  onAddParamRow: () => void;
  onOutputSchemaTextChange: (val: string) => void;
}) {
  return (
    <View style={{ gap: 14 }}>
      {/* Parameters section */}
      <View
        style={{
          borderRadius: corner.field,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: cardEdge(),
          padding: 12,
          gap: 10,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Text style={{ fontSize: 13, fontWeight: "600", color: colors.text }}>
            {L("Input Parameters", "入参定义")}
          </Text>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <If when={props.paramMode === "form" && props.missingTemplateParamsCount > 0}>
              <Button
                size="sm"
                variant="outline"
                label={L("Sync {{...}}", "从 {{占位符}} 同步")}
                testID="tool-sync-params-btn"
                onPress={props.onSyncTemplateParams}
              />
            </If>
            <Segmented
              size="small"
              value={props.paramMode}
              options={[
                { value: "form", label: L("Form", "表单"), testID: "tool-param-mode-form" },
                { value: "json", label: "JSON Schema", testID: "tool-param-mode-json" },
              ]}
              onChange={props.onSwitchParamMode}
            />
          </View>
        </View>

        <If
          when={props.paramMode === "form"}
          else={
            <Textarea
              testID="tool-schema-json-input"
              value={props.schemaText}
              monospace
              minHeight={140}
              onChange={props.onSchemaTextChange}
            />
          }
        >
          <View style={{ gap: 8 }}>
            <If when={props.params.length === 0}>
              <View style={{ gap: 8 }}>
                <Text style={{ fontSize: 12.5, color: colors.muted }}>
                  {L(
                    "Optional when using {{placeholders}}: parameters are inferred automatically unless you add an explicit schema.",
                    "使用 {{占位符}} 时可留空：系统将自动推断入参；如需自定义类型或枚举可手动添加参数。",
                  )}
                </Text>
                <If when={!props.hasExplicitParams}>
                  <View testID="tool-inferred-params-preview" style={{ gap: 6 }}>
                    <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.faint }}>
                      {L(
                        "Auto-inferred parameters preview:",
                        "自动推断的入参 Schema 预览：",
                      )}
                    </Text>
                    <CodeBlock text={props.inferredParamsJson} />
                  </View>
                </If>
              </View>
            </If>
            <Each of={props.params} key={(row) => String(row.id)}>
              {(row, idx) => (
                <View
                  style={{
                    padding: 10,
                    borderRadius: corner.control,
                    borderCurve: "continuous",
                    backgroundColor: alpha(colors.text, 0.03),
                    gap: 8,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <Input
                      testID={`tool-param-name-${idx()}`}
                      value={row().name}
                      placeholder={L("param_name", "参数名")}
                      onChange={(val) => props.onUpdateParamRow(row().id, { name: val })}
                      style={{ flex: 1 }}
                    />
                    <View style={{ width: 112 }}>
                      <SelectField
                        size="sm"
                        testID={`tool-param-type-${idx()}`}
                        value={row().type}
                        items={PARAM_TYPES}
                        onChange={(val) => {
                          const nextType = (val ?? "string") as ToolParamType;
                          props.onUpdateParamRow(row().id, {
                            type: nextType,
                            itemType: nextType === "array" ? (row().itemType || "string") : row().itemType,
                            secret: nextType === "string" ? Boolean(row().secret) : false,
                          });
                        }}
                      />
                    </View>
                    <If when={row().type === "string"}>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Text style={{ fontSize: 12, color: colors.muted }}>
                          {L("Secret", "凭据")}
                        </Text>
                        <Switch
                          testID={`tool-param-secret-${idx()}`}
                          checked={Boolean(row().secret)}
                          onChange={(val) => props.onUpdateParamRow(row().id, { secret: val })}
                        />
                      </View>
                    </If>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <Text style={{ fontSize: 12, color: colors.muted }}>
                        {L("Req", "必填")}
                      </Text>
                      <Switch
                        checked={row().required}
                        onChange={(val) => props.onUpdateParamRow(row().id, { required: val })}
                      />
                    </View>
                    <IconButton
                      icon="trash"
                      size="sm"
                      label={L("Remove parameter", "删除参数")}
                      onPress={() => props.onRemoveParamRow(row().id)}
                    />
                  </View>
                  <If when={row().type === "array"}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Text style={{ fontSize: 12, color: colors.muted }}>
                        {L("Array item type", "数组元素类型")}
                      </Text>
                      <View style={{ width: 112 }}>
                        <SelectField
                          size="sm"
                          testID={`tool-param-item-type-${idx()}`}
                          value={row().itemType}
                          items={ARRAY_ITEM_TYPES}
                          onChange={(val) => {
                            const nextItemType = (val ?? "string") as ToolArrayItemType;
                            const nextExtra = row().extraSchema ? { ...row().extraSchema } : undefined;
                            if (nextExtra) {
                              delete nextExtra.items;
                            }
                            props.onUpdateParamRow(row().id, {
                              itemType: nextItemType,
                              extraSchema:
                                nextExtra && Object.keys(nextExtra).length > 0 ? nextExtra : undefined,
                            });
                          }}
                        />
                      </View>
                    </View>
                  </If>
                  <If when={row().type === "any"}>
                    <Text style={{ fontSize: 11.5, color: colors.faint }}>
                      {L(
                        "Accepts string, object, array, or number (no JSON Schema type constraint).",
                        "不限制类型，可接收字符串、JSON 对象或数组。",
                      )}
                    </Text>
                  </If>
                  <Input
                    value={row().description}
                    placeholder={L("Parameter description…", "参数说明…")}
                    onChange={(val) => props.onUpdateParamRow(row().id, { description: val })}
                  />
                </View>
              )}
            </Each>
            <View style={{ flexDirection: "row", justifyContent: "flex-start" }}>
              <Button
                size="sm"
                variant="ghost"
                icon="plus"
                label={L("Add parameter", "添加参数")}
                testID="tool-add-param-btn"
                onPress={props.onAddParamRow}
              />
            </View>
          </View>
        </If>
      </View>

      {/* Output schema */}
      <Field
        label={L("Output Schema (optional JSON Schema)", "输出 Schema（可选 JSON Schema）")}
        description={L(
          "When set, tool JSON outputs are validated at runtime and in static template checks.",
          "填写后将在运行时校验工具返回的 JSON 结构，并在工作流静态检查中校验引用字段。",
        )}
      >
        <Textarea
          testID="tool-output-schema-input"
          value={props.outputSchemaText}
          monospace
          minHeight={84}
          placeholder={'{\n  "type": "object",\n  "properties": { "ok": { "type": "boolean" } },\n  "required": ["ok"]\n}'}
          onChange={props.onOutputSchemaTextChange}
        />
      </Field>
    </View>
  );
}
