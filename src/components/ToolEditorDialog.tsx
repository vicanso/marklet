import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import {
  extractTemplateParams,
  formatKeyValueLines,
  parseKeyValueLines,
  splitCommandLine,
  suggestToolNameFromCommand,
} from "../lib/shellSplit";
import { upsertTool } from "../store/appStore";
import type { ToolConfig } from "../store/types";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  IconButton,
  Input,
  ModalDialog,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../ui";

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
  extraSchema?: Record<string, unknown>;
}

const HTTP_METHODS = [
  { value: "GET", title: "GET" },
  { value: "POST", title: "POST" },
  { value: "PUT", title: "PUT" },
  { value: "PATCH", title: "PATCH" },
  { value: "DELETE", title: "DELETE" },
];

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
      if (k === "type" || k === "description") continue;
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

export function ToolEditorDialog(props: {
  open: boolean;
  initial: ToolConfig | null;
  onOpenChange: (open: boolean) => void;
}) {
  const sectionTab = signal<"setup" | "params">("setup");
  const toolType = signal<"bash" | "http" | "ts">("bash");
  const displayName = signal("");
  const name = signal("");
  const description = signal("");

  const quickCommand = signal("");
  const command = signal("");
  const argsText = signal("");
  const cwd = signal("");

  const method = signal<string | null>("GET");
  const url = signal("");
  const headersText = signal("");
  const bodyText = signal("");

  const tsRuntime = signal<"sandbox" | "host">("sandbox");
  const tsSourceMode = signal<"script" | "code">("script");
  const tsScript = signal("");
  const tsCode = signal(
    "export default async function (input: Record<string, unknown>, ctx) {\n  return { ok: true, input };\n}\n",
  );
  const tsEnvText = signal("");

  const paramMode = signal<"form" | "json">("form");
  const hasExplicitParams = signal(false);
  const baseSchema = signal<Record<string, unknown> | null>(null);
  const params = signal<ParamRow[]>([]);
  const schemaText = signal('{\n  "type": "object",\n  "properties": {},\n  "additionalProperties": false\n}');
  const outputSchemaText = signal("");

  const timeoutMs = signal("10000");
  const maxOutputChars = signal("8000");
  const requireApproval = signal(false);

  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    sectionTab.set("setup");
    errorMsg.set(null);
    quickCommand.set("");

    if (init) {
      toolType.set(init.type === "http" ? "http" : init.type === "ts" ? "ts" : "bash");
      displayName.set(init.display_name ?? "");
      name.set(init.name);
      description.set(init.description ?? "");
      command.set(init.command ?? "");
      argsText.set((init.args ?? []).join("\n"));
      cwd.set(init.cwd ?? "");
      method.set(init.method ?? "GET");
      url.set(init.url ?? "");
      headersText.set(formatKeyValueLines(init.headers, ":"));
      bodyText.set(init.body !== undefined && init.body !== null ? JSON.stringify(init.body, null, 2) : "");
      tsRuntime.set(init.runtime === "host" ? "host" : "sandbox");
      const hasInline = Boolean(init.code && init.code.trim());
      tsSourceMode.set(hasInline ? "code" : "script");
      tsScript.set(init.script ?? "");
      tsCode.set(
        init.code ??
          "export default async function (input: Record<string, unknown>, ctx) {\n  return { ok: true, input };\n}\n",
      );
      tsEnvText.set(formatKeyValueLines(init.env, "="));
      const explicitSchema =
        init.parameters && typeof init.parameters === "object" ? init.parameters : null;
      hasExplicitParams.set(Boolean(explicitSchema));
      const schemaObj = (explicitSchema ?? { type: "object", properties: {}, additionalProperties: false }) as Record<
        string,
        unknown
      >;
      baseSchema.set(schemaObj);
      paramMode.set(schemaRequiresJsonMode(schemaObj) ? "json" : "form");
      params.set(rowsFromSchema(schemaObj));
      schemaText.set(JSON.stringify(schemaObj, null, 2));
      outputSchemaText.set(
        init.output_schema && typeof init.output_schema === "object"
          ? JSON.stringify(init.output_schema, null, 2)
          : "",
      );
      timeoutMs.set(String(init.timeout_ms ?? 10000));
      maxOutputChars.set(String(init.max_output_chars ?? 8000));
      requireApproval.set(Boolean(init.require_approval));
    } else {
      toolType.set("bash");
      displayName.set("");
      name.set("");
      description.set("");
      command.set("");
      argsText.set("");
      cwd.set("");
      method.set("GET");
      url.set("");
      headersText.set("");
      bodyText.set("");
      tsRuntime.set("sandbox");
      tsSourceMode.set("script");
      tsScript.set("");
      tsCode.set(
        "export default async function (input: Record<string, unknown>, ctx) {\n  return { ok: true, input };\n}\n",
      );
      tsEnvText.set("");
      hasExplicitParams.set(false);
      baseSchema.set(null);
      paramMode.set("form");
      params.set([]);
      schemaText.set('{\n  "type": "object",\n  "properties": {},\n  "additionalProperties": false\n}');
      outputSchemaText.set("");
      timeoutMs.set("10000");
      maxOutputChars.set("8000");
      requireApproval.set(false);
    }
  });

  const handleParseQuickCommand = () => {
    const raw = quickCommand().trim();
    if (!raw) return;
    const parsed = splitCommandLine(raw);
    if (!parsed.command) return;
    command.set(parsed.command);
    argsText.set(parsed.args.join("\n"));
    if (!name().trim()) {
      const suggested = suggestToolNameFromCommand(parsed.command);
      if (suggested) name.set(suggested);
    }
  };

  const detectedTemplateParams = () =>
    extractTemplateParams(
      toolType() === "bash"
        ? [command(), argsText(), cwd()]
        : toolType() === "http"
          ? [url(), headersText(), bodyText()]
          : [],
    );

  const missingTemplateParams = () => {
    const existing = new Set(params().map((r) => r.name.trim()).filter(Boolean));
    return detectedTemplateParams().filter((p) => !existing.has(p));
  };

  const handleSyncTemplateParams = () => {
    const missing = missingTemplateParams();
    if (missing.length === 0) return;
    params.update((prev) => [
      ...prev,
      ...missing.map((m) => ({
        id: nextRowId++,
        name: m,
        type: "string" as const,
        itemType: "string" as const,
        description: "",
        required: true,
      })),
    ]);
  };

  const handleSwitchParamMode = (nextMode: "form" | "json") => {
    if (nextMode === paramMode()) return;
    errorMsg.set(null);
    if (nextMode === "json") {
      hasExplicitParams.set(true);
      schemaText.set(JSON.stringify(rowsToSchema(params(), baseSchema()), null, 2));
      paramMode.set("json");
      return;
    }
    try {
      const parsed = JSON.parse(schemaText()) as Record<string, unknown>;
      hasExplicitParams.set(true);
      baseSchema.set(parsed);
      params.set(rowsFromSchema(parsed));
      paramMode.set("form");
    } catch (err) {
      errorMsg.set(
        L(
          `Invalid parameters JSON schema: ${err instanceof Error ? err.message : String(err)}`,
          `参数 JSON Schema 格式错误：${err instanceof Error ? err.message : String(err)}`,
        ),
      );
    }
  };

  const updateParamRow = (id: number, patch: Partial<ParamRow>) => {
    hasExplicitParams.set(true);
    params.update((prev) => prev.map((r) => (r.id === id ? { ...r, ...patch } : r)));
  };

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);

    const toolName = name().trim();
    if (!toolName) {
      errorMsg.set(L("Tool name is required.", "请输入工具名称。"));
      sectionTab.set("setup");
      return;
    }
    if (!/^[a-z0-9_.-]+$/.test(toolName)) {
      errorMsg.set(L("Tool name may only contain lowercase letters, digits, _, ., and -.", "工具名称仅支持小写字母、数字、下划线、点号与连字符。"));
      sectionTab.set("setup");
      return;
    }

    let parameters: Record<string, unknown> | undefined;
    if (paramMode() === "json") {
      try {
        parameters = JSON.parse(schemaText()) as Record<string, unknown>;
      } catch (err) {
        errorMsg.set(
          L(
            `Invalid parameters JSON schema: ${err instanceof Error ? err.message : String(err)}`,
            `参数 JSON Schema 格式无效：${err instanceof Error ? err.message : String(err)}`,
          ),
        );
        sectionTab.set("params");
        return;
      }
    } else if (params().length > 0 || hasExplicitParams()) {
      parameters = rowsToSchema(params(), baseSchema());
    }

    let outputSchema: Record<string, unknown> | undefined;
    const rawOutSchema = outputSchemaText().trim();
    if (rawOutSchema) {
      try {
        const parsedOut = JSON.parse(rawOutSchema) as unknown;
        if (!parsedOut || typeof parsedOut !== "object" || Array.isArray(parsedOut)) {
          throw new Error("must be a JSON object");
        }
        outputSchema = parsedOut as Record<string, unknown>;
      } catch (err) {
        errorMsg.set(
          L(
            `Invalid output_schema JSON: ${err instanceof Error ? err.message : String(err)}`,
            `output_schema JSON 格式无效：${err instanceof Error ? err.message : String(err)}`,
          ),
        );
        sectionTab.set("params");
        return;
      }
    }

    let parsedBody: unknown = undefined;
    if (toolType() === "http" && bodyText().trim()) {
      try {
        parsedBody = JSON.parse(bodyText());
      } catch {
        parsedBody = bodyText();
      }
    }

    const parsedTimeout = Number.parseInt(timeoutMs().trim(), 10);
    const parsedMaxChars = Number.parseInt(maxOutputChars().trim(), 10);

    const currentType = toolType();
    const isTs = currentType === "ts";
    const parsedTsEnv =
      isTs && tsRuntime() === "host" ? parseKeyValueLines(tsEnvText(), "=") : undefined;

    const payload: ToolConfig = {
      name: toolName,
      display_name: displayName().trim() || undefined,
      type: currentType,
      description: description().trim(),
      command: currentType === "bash" ? command().trim() || undefined : undefined,
      args:
        currentType === "bash"
          ? argsText()
              .split(/\r?\n/)
              .map((line) => line.trimEnd())
              .filter((line) => line.length > 0)
          : undefined,
      cwd:
        (currentType === "bash" || (isTs && tsRuntime() === "host")) && cwd().trim()
          ? cwd().trim()
          : undefined,
      runtime: isTs ? tsRuntime() : undefined,
      script: isTs && tsSourceMode() === "script" ? tsScript().trim() || undefined : undefined,
      code: isTs && tsSourceMode() === "code" ? (tsCode().trim() ? tsCode() : undefined) : undefined,
      env: parsedTsEnv && Object.keys(parsedTsEnv).length > 0 ? parsedTsEnv : undefined,
      url: currentType === "http" ? url().trim() || undefined : undefined,
      method: currentType === "http" ? (method() ?? "GET") : undefined,
      headers: currentType === "http" ? parseKeyValueLines(headersText(), ":") : undefined,
      body: currentType === "http" ? parsedBody : undefined,
      timeout_ms: Number.isFinite(parsedTimeout) && parsedTimeout >= 100 ? parsedTimeout : 10000,
      max_output_chars: Number.isFinite(parsedMaxChars) && parsedMaxChars > 0 ? parsedMaxChars : 8000,
      require_approval: requireApproval(),
      parameters,
      output_schema: outputSchema,
    };

    if (payload.type === "bash" && !payload.command) {
      errorMsg.set(L("Executable command is required for Bash tools.", "Bash 工具必须填写可执行命令。"));
      sectionTab.set("setup");
      return;
    }
    if (payload.type === "http" && !payload.url) {
      errorMsg.set(L("Request URL is required for HTTP tools.", "HTTP 工具必须填写请求 URL。"));
      sectionTab.set("setup");
      return;
    }
    if (payload.type === "ts" && !payload.script && !payload.code) {
      errorMsg.set(
        tsSourceMode() === "script"
          ? L("Script file path is required for TypeScript tools.", "请填写 TypeScript 脚本路径。")
          : L("Inline TypeScript code is required.", "请填写内联 TypeScript 代码。"),
      );
      sectionTab.set("setup");
      return;
    }

    saving.set(true);
    try {
      await upsertTool(payload, props.initial?.name);
      props.onOpenChange(false);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  return (
    <ModalDialog
      open={props.open}
      testID="tool-editor-dialog"
      width={620}
      title={props.initial ? L(`Edit Tool: ${props.initial.name}`, `编辑工具：${props.initial.name}`) : L("New Tool", "新建工具")}
      description={L(
        "Configure a Bash command, HTTP endpoint, or TypeScript tool and save straight into config/tools.yaml.",
        "配置本地命令行、HTTP 接口或 TypeScript 工具，保存后将自动写入 config/tools.yaml 并立即生效。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Segmented
            size="small"
            value={sectionTab()}
            options={[
              { value: "setup", label: L("Setup & Approval", "基础与审批"), testID: "tool-editor-tab-setup" },
              {
                value: "params",
                label: L("Parameters & Limits", "入参与限制"),
                count: params().length > 0 ? params().length : undefined,
                testID: "tool-editor-tab-params",
              },
            ]}
            onChange={(v) => sectionTab.set(v)}
          />
          <If when={sectionTab() === "setup"}>
            <Segmented
              size="small"
              value={toolType()}
              options={[
                { value: "bash", label: L("Bash", "本地命令"), testID: "tool-type-bash" },
                { value: "http", label: "HTTP", testID: "tool-type-http" },
                { value: "ts", label: "TypeScript", testID: "tool-type-ts" },
              ]}
              onChange={(v) => toolType.set(v)}
            />
          </If>
        </View>

        <Scroll style={{ maxHeight: 490 }}>
          <If
            when={sectionTab() === "setup"}
            else={
              <View style={{ gap: 14, paddingRight: 4 }}>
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
                      <If when={paramMode() === "form" && missingTemplateParams().length > 0}>
                        <Button
                          size="sm"
                          variant="outline"
                          label={L("Sync {{...}}", "从 {{占位符}} 同步")}
                          testID="tool-sync-params-btn"
                          onPress={handleSyncTemplateParams}
                        />
                      </If>
                      <Segmented
                        size="small"
                        value={paramMode()}
                        options={[
                          { value: "form", label: L("Form", "表单"), testID: "tool-param-mode-form" },
                          { value: "json", label: "JSON Schema", testID: "tool-param-mode-json" },
                        ]}
                        onChange={handleSwitchParamMode}
                      />
                    </View>
                  </View>

                  <If
                    when={paramMode() === "form"}
                    else={
                      <Textarea
                        testID="tool-schema-json-input"
                        value={schemaText()}
                        monospace
                        minHeight={140}
                        onChange={(val) => schemaText.set(val)}
                      />
                    }
                  >
                    <View style={{ gap: 8 }}>
                      <If when={params().length === 0}>
                        <Text style={{ fontSize: 12.5, color: colors.muted }}>
                          {L(
                            "No parameters required (fixed-argument tool). Add rows only if passing {{param}} variables.",
                            "当前无参数（固定参数工具直接留空即可）。如使用了 {{param}} 变量，请添加对应参数。",
                          )}
                        </Text>
                      </If>
                      <Each of={params()} key={(row) => String(row.id)}>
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
                                onChange={(val) => updateParamRow(row().id, { name: val })}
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
                                    updateParamRow(row().id, {
                                      type: nextType,
                                      itemType: nextType === "array" ? (row().itemType || "string") : row().itemType,
                                    });
                                  }}
                                />
                              </View>
                              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                                <Text style={{ fontSize: 12, color: colors.muted }}>
                                  {L("Req", "必填")}
                                </Text>
                                <Switch
                                  checked={row().required}
                                  onChange={(val) => updateParamRow(row().id, { required: val })}
                                />
                              </View>
                              <IconButton
                                icon="trash"
                                size="sm"
                                label={L("Remove parameter", "删除参数")}
                                onPress={() => params.update((prev) => prev.filter((p) => p.id !== row().id))}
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
                                      updateParamRow(row().id, {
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
                              onChange={(val) => updateParamRow(row().id, { description: val })}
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
                          onPress={() => {
                            hasExplicitParams.set(true);
                            params.update((prev) => [
                              ...prev,
                              {
                                id: nextRowId++,
                                name: "",
                                type: "string",
                                itemType: "string",
                                description: "",
                                required: true,
                              },
                            ]);
                          }}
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
                    value={outputSchemaText()}
                    monospace
                    minHeight={84}
                    placeholder={'{\n  "type": "object",\n  "properties": { "ok": { "type": "boolean" } },\n  "required": ["ok"]\n}'}
                    onChange={(val) => outputSchemaText.set(val)}
                  />
                </Field>

                {/* Execution limits */}
                <View style={{ flexDirection: "row", gap: 12 }}>
                  <View style={{ flex: 1 }}>
                    <Field label={L("Timeout (ms)", "超时时间 (ms)")}>
                      <Input
                        value={timeoutMs()}
                        placeholder="10000"
                        onChange={(val) => timeoutMs.set(val)}
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1 }}>
                    <Field label={L("Max output chars", "最大输出字符数")}>
                      <Input
                        value={maxOutputChars()}
                        placeholder="8000"
                        onChange={(val) => maxOutputChars.set(val)}
                      />
                    </Field>
                  </View>
                </View>
              </View>
            }
          >
            <View style={{ gap: 12, paddingRight: 4 }}>
              <View style={{ flexDirection: "row", gap: 10 }}>
                <View style={{ flex: 1 }}>
                  <Field label={L("Display Name (optional)", "显示名称（可选）")}>
                    <Input
                      testID="tool-display-name-input"
                      value={displayName()}
                      placeholder={L("e.g. Query Service Logs", "例如：查询服务日志")}
                      onChange={(val) => displayName.set(val)}
                    />
                  </Field>
                </View>
                <View style={{ flex: 1 }}>
                  <Field label={L("Tool ID", "工具标识 (ID)")} required>
                    <Input
                      testID="tool-name-input"
                      value={name()}
                      placeholder="query_logs"
                      onChange={(val) => name.set(val)}
                    />
                  </Field>
                </View>
              </View>

              <Field label={L("Description", "功能说明")}>
                <Input
                  testID="tool-desc-input"
                  value={description()}
                  placeholder={L("What this tool does and when the workflow should call it", "描述工具用途，供工作流与大模型理解何时调用")}
                  onChange={(val) => description.set(val)}
                />
              </Field>

              <If when={toolType() === "bash"}>
                <View style={{ gap: 10 }}>
                  <Field
                    label={L("Quick Parse Full Command", "快速解析完整命令行")}
                    description={L(
                      "Paste a full CLI command with quoted arguments, then click Parse.",
                      "粘贴完整命令（支持带空格和引号的参数），点击「解析填充」即可自动拆分。",
                    )}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Input
                        testID="tool-quick-cmd-input"
                        value={quickCommand()}
                        placeholder={L(
                          'my-cli "quoted arg" --json --limit {{limit}}',
                          'my-cli "含空格参数" --json --limit {{limit}}',
                        )}
                        onChange={(val) => quickCommand.set(val)}
                        onSubmit={handleParseQuickCommand}
                        style={{ flex: 1 }}
                      />
                      <Button
                        size="sm"
                        variant="secondary"
                        label={L("Parse", "解析填充")}
                        testID="tool-parse-cmd-btn"
                        onPress={handleParseQuickCommand}
                      />
                    </View>
                  </Field>

                  <View style={{ flexDirection: "row", gap: 10 }}>
                    <View style={{ flex: 1 }}>
                      <Field label={L("Executable Command", "可执行命令")} required>
                        <Input
                          testID="tool-command-input"
                          value={command()}
                          placeholder="/usr/local/bin/my-cli"
                          onChange={(val) => command.set(val)}
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 1 }}>
                      <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
                        <Input
                          value={cwd()}
                          placeholder={L("Workspace root", "默认当前工作区目录")}
                          onChange={(val) => cwd.set(val)}
                        />
                      </Field>
                    </View>
                  </View>

                  <Field
                    label={L("Arguments (one per line)", "命令参数（每行一个参数）")}
                    description={L(
                      "Use {{param}} for dynamic variables.",
                      "含空格参数无需引号；动态传参请写成 {{param}}。",
                    )}
                  >
                    <Textarea
                      testID="tool-args-input"
                      value={argsText()}
                      monospace
                      minHeight={78}
                      placeholder={"--format\njson\n--limit\n{{limit}}"}
                      onChange={(val) => argsText.set(val)}
                    />
                  </Field>
                </View>
              </If>

              <If when={toolType() === "http"}>
                <View style={{ gap: 12 }}>
                  <View style={{ flexDirection: "row", gap: 10 }}>
                    <View style={{ width: 120 }}>
                      <Field label={L("Method", "请求方法")}>
                        <SelectField
                          value={method()}
                          items={HTTP_METHODS}
                          onChange={(val) => method.set(val)}
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 1 }}>
                      <Field label={L("Endpoint URL", "请求地址 (URL)")} required>
                        <Input
                          value={url()}
                          placeholder="https://api.example.com/v1/orders/{{order_id}}"
                          onChange={(val) => url.set(val)}
                        />
                      </Field>
                    </View>
                  </View>
                  <Field label={L("Headers (Header: Value per line)", "请求头（每行一条 Header: Value）")}>
                    <Textarea
                      value={headersText()}
                      monospace
                      minHeight={64}
                      placeholder="Authorization: Bearer {{secret.API_TOKEN}}"
                      onChange={(val) => headersText.set(val)}
                    />
                  </Field>
                  <Field label={L("Request Body JSON (optional)", "请求体 JSON（可选）")}>
                    <Textarea
                      value={bodyText()}
                      monospace
                      minHeight={68}
                      placeholder={'{\n  "query": "{{question}}"\n}'}
                      onChange={(val) => bodyText.set(val)}
                    />
                  </Field>
                </View>
              </If>

              <If when={toolType() === "ts"}>
                <View style={{ gap: 12 }}>
                  <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10, flexWrap: "wrap" }}>
                    <View style={{ flex: 1, minWidth: 210 }}>
                      <Field
                        label={L("Execution Runtime", "执行运行时")}
                        description={L(
                          "Sandbox is pure QuickJS (zero I/O); Host runs Bun/Node with local APIs.",
                          "Sandbox 为内嵌 QuickJS 沙箱（零 IO）；Host 调用本地 Bun/Node 进程。",
                        )}
                      >
                        <Segmented
                          size="small"
                          fill
                          value={tsRuntime()}
                          options={[
                            { value: "sandbox", label: L("Sandbox (QuickJS)", "沙箱 (QuickJS)"), testID: "tool-ts-runtime-sandbox" },
                            { value: "host", label: L("Host (Bun / Node)", "宿主 (Bun / Node)"), testID: "tool-ts-runtime-host" },
                          ]}
                          onChange={(v) => tsRuntime.set(v)}
                        />
                      </Field>
                    </View>
                    <View style={{ flex: 1, minWidth: 200 }}>
                      <Field label={L("Source", "源码来源")}>
                        <Segmented
                          size="small"
                          fill
                          value={tsSourceMode()}
                          options={[
                            { value: "script", label: L("Script file (.ts)", "脚本文件 (.ts)"), testID: "tool-ts-source-script" },
                            { value: "code", label: L("Inline code", "内联代码"), testID: "tool-ts-source-code" },
                          ]}
                          onChange={(v) => tsSourceMode.set(v)}
                        />
                      </Field>
                    </View>
                  </View>

                  <If
                    when={tsSourceMode() === "script"}
                    else={
                      <Field
                        label={L("Inline TypeScript (export default async function)", "内联 TypeScript 代码（导出 export default）")}
                        required
                      >
                        <Textarea
                          testID="tool-ts-code-input"
                          value={tsCode()}
                          monospace
                          minHeight={130}
                          onChange={(val) => tsCode.set(val)}
                        />
                      </Field>
                    }
                  >
                    <Field
                      label={L("Script File Path", "TypeScript 脚本路径")}
                      description={L(
                        "Workspace-relative .ts file exporting `export default async function (input, ctx)`.",
                        "相对于当前工作区的 .ts 文件，默认导出 `export default async function (input, ctx)`。",
                      )}
                      required
                    >
                      <Input
                        testID="tool-ts-script-input"
                        value={tsScript()}
                        placeholder="./scripts/my_tool.ts"
                        onChange={(val) => tsScript.set(val)}
                      />
                    </Field>
                  </If>

                  <If when={tsRuntime() === "host"}>
                    <View style={{ gap: 10 }}>
                      <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
                        <Input
                          value={cwd()}
                          placeholder={L("Workspace root", "默认当前工作区目录")}
                          onChange={(val) => cwd.set(val)}
                        />
                      </Field>
                      <Field
                        label={L("Environment & Secrets (KEY=VALUE per line)", "环境变量与密钥（每行一条 KEY=VALUE）")}
                        description={L(
                          "Reference secrets as API_KEY=${MY_API_KEY}; redacted automatically in outputs.",
                          "支持引用密钥如 API_KEY=${MY_API_KEY}，执行输出会自动脱敏。",
                        )}
                      >
                        <Textarea
                          testID="tool-ts-env-input"
                          value={tsEnvText()}
                          monospace
                          minHeight={64}
                          placeholder={"WECOM_CHAT_ID=${MARKLET_WECOM_CHAT_ID}\nMARKLET_WECOM_DRY_RUN=1"}
                          onChange={(val) => tsEnvText.set(val)}
                        />
                      </Field>
                    </View>
                  </If>
                </View>
              </If>

              {/* Human approval toggle immediately accessible on Setup tab */}
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  padding: 12,
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: alpha(colors.text, 0.025),
                }}
              >
                <View style={{ flex: 1, paddingRight: 12, gap: 2 }}>
                  <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                    {L("Require human approval", "执行前需要人工审批")}
                  </Text>
                  <Text style={{ fontSize: 12, color: colors.muted }}>
                    {L(
                      "Pause the run and ask for confirmation before running this tool.",
                      "开启后每次调用此工具都会先暂停并等待人工批准。",
                    )}
                  </Text>
                </View>
                <Switch
                  testID="tool-require-approval-switch"
                  checked={requireApproval()}
                  onChange={(val) => requireApproval.set(val)}
                />
              </View>
            </View>
          </If>
        </Scroll>

        <If when={Boolean(errorMsg())}>
          <Text style={{ fontSize: 12.5, color: colors.danger }}>{errorMsg()!}</Text>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
          <Button variant="ghost" label={L("Cancel", "取消")} onPress={() => props.onOpenChange(false)} />
          <Button
            variant="primary"
            icon="save"
            label={L("Save Tool", "保存工具")}
            loading={saving()}
            testID="tool-save-btn"
            onPress={() => void handleSave()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
