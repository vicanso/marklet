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
  AdvancedSection,
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Input,
  ModalDialog,
  NumberField,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../ui";
import {
  allocateParamRow,
  type ParamRow,
  rowsFromSchema,
  rowsToSchema,
  schemaRequiresJsonMode,
  type ToolArrayItemType,
  type ToolParamType,
  ToolSchemaBuilderSection,
} from "./tool-editor/ToolSchemaBuilder";
import { countToolAdvancedConfig, inferClientToolParameters } from "./workflow-builder/helpers";

export {
  type ParamRow,
  rowsFromSchema,
  rowsToSchema,
  schemaRequiresJsonMode,
  type ToolArrayItemType,
  type ToolParamType,
};

const HTTP_METHODS = [
  { value: "GET", title: "GET" },
  { value: "POST", title: "POST" },
  { value: "PUT", title: "PUT" },
  { value: "PATCH", title: "PATCH" },
  { value: "DELETE", title: "DELETE" },
];

export function ToolEditorDialog(props: {
  open: boolean;
  initial: ToolConfig | null;
  onOpenChange: (open: boolean) => void;
}) {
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

  const timeoutMs = signal<number | null>(10000);
  const maxOutputChars = signal<number | null>(8000);
  const requireApproval = signal(false);

  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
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
      timeoutMs.set(init.timeout_ms ?? 10000);
      maxOutputChars.set(init.max_output_chars ?? 8000);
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
      timeoutMs.set(10000);
      maxOutputChars.set(8000);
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
    hasExplicitParams.set(true);
    params.update((prev) => [...prev, ...missing.map((m) => allocateParamRow({ name: m }))]);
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
      return;
    }
    if (!/^[a-z0-9_.-]+$/.test(toolName)) {
      errorMsg.set(
        L(
          "Tool name may only contain lowercase letters, digits, _, ., and -.",
          "工具名称仅支持小写字母、数字、下划线、点号与连字符。",
        ),
      );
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

    const parsedTimeout = timeoutMs();
    const parsedMaxChars = maxOutputChars();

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
      timeout_ms: parsedTimeout !== null && Number.isFinite(parsedTimeout) && parsedTimeout >= 100 ? Math.round(parsedTimeout) : 10000,
      max_output_chars: parsedMaxChars !== null && Number.isFinite(parsedMaxChars) && parsedMaxChars > 0 ? Math.round(parsedMaxChars) : 8000,
      require_approval: requireApproval(),
      parameters,
      output_schema: outputSchema,
    };

    if (payload.type === "bash" && !payload.command) {
      errorMsg.set(L("Executable command is required for Bash tools.", "Bash 工具必须填写可执行命令。"));
      return;
    }
    if (payload.type === "http" && !payload.url) {
      errorMsg.set(L("Request URL is required for HTTP tools.", "HTTP 工具必须填写请求 URL。"));
      return;
    }
    if (payload.type === "ts" && !payload.script && !payload.code) {
      errorMsg.set(
        tsSourceMode() === "script"
          ? L("Script file path is required for TypeScript tools.", "请填写 TypeScript 脚本路径。")
          : L("Inline TypeScript code is required.", "请填写内联 TypeScript 代码。"),
      );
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

  const toolAdvancedCount = () =>
    countToolAdvancedConfig({
      timeoutMs: timeoutMs() !== null ? String(timeoutMs()) : "10000",
      maxOutputChars: maxOutputChars() !== null ? String(maxOutputChars()) : "8000",
      cwd: cwd(),
      envText: tsEnvText(),
      hasExplicitParams: hasExplicitParams() || params().length > 0,
      outputSchemaText: outputSchemaText(),
      toolType: toolType(),
      tsRuntime: tsRuntime(),
    });

  const inferredParamsJson = () =>
    JSON.stringify(
      inferClientToolParameters({
        toolType: toolType(),
        argsLines: argsText()
          .split(/\r?\n/)
          .map((line) => line.trimEnd())
          .filter((line) => line.length > 0),
        url: url(),
        headersText: headersText(),
        bodyText: bodyText(),
      }),
      null,
      2,
    );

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
            value={toolType()}
            options={[
              { value: "bash", label: L("Bash", "本地命令"), testID: "tool-type-bash" },
              { value: "http", label: "HTTP", testID: "tool-type-http" },
              { value: "ts", label: "TypeScript", testID: "tool-type-ts" },
            ]}
            onChange={(v) => toolType.set(v)}
          />
        </View>

        <Scroll style={{ maxHeight: 490 }}>
          <View style={{ gap: 12, paddingRight: 4 }}>
            {/* Basic Tier */}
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

                <Field label={L("Executable Command", "可执行命令")} required>
                  <Input
                    testID="tool-command-input"
                    value={command()}
                    placeholder="/usr/local/bin/my-cli"
                    onChange={(val) => command.set(val)}
                  />
                </Field>

                <Field
                  label={L("Arguments (one per line)", "命令参数（每行一个参数）")}
                  description={L(
                    "Use {{param}} or {{param?}} for dynamic variables.",
                    "含空格参数无需引号；动态传参请写成 {{param}} 或可选 {{param?}}。",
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
              </View>
            </If>

            {/* Human approval toggle is always in Basic tier (never hidden) */}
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

            {/* Advanced Tier */}
            <AdvancedSection
              testID="tool-advanced-section"
              configuredCount={toolAdvancedCount()}
              resetKey={`${props.open ? 1 : 0}:${props.initial?.name ?? "__new__"}`}
            >
              <View style={{ gap: 14 }}>
                <If when={toolType() === "bash" || (toolType() === "ts" && tsRuntime() === "host")}>
                  <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
                    <Input
                      value={cwd()}
                      placeholder={L("Workspace root", "默认当前工作区目录")}
                      onChange={(val) => cwd.set(val)}
                    />
                  </Field>
                </If>

                <If when={toolType() === "ts" && tsRuntime() === "host"}>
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
                </If>

                <ToolSchemaBuilderSection
                  paramMode={paramMode()}
                  hasExplicitParams={hasExplicitParams()}
                  params={params()}
                  schemaText={schemaText()}
                  outputSchemaText={outputSchemaText()}
                  missingTemplateParamsCount={missingTemplateParams().length}
                  inferredParamsJson={inferredParamsJson()}
                  onSwitchParamMode={handleSwitchParamMode}
                  onSyncTemplateParams={handleSyncTemplateParams}
                  onSchemaTextChange={(val) => schemaText.set(val)}
                  onUpdateParamRow={updateParamRow}
                  onRemoveParamRow={(id) => params.update((prev) => prev.filter((p) => p.id !== id))}
                  onAddParamRow={() => {
                    hasExplicitParams.set(true);
                    params.update((prev) => [...prev, allocateParamRow()]);
                  }}
                  onOutputSchemaTextChange={(val) => outputSchemaText.set(val)}
                />

                {/* Execution limits */}
                <View style={{ flexDirection: "row", gap: 16, flexWrap: "wrap" }}>
                  <Field label={L("Timeout (ms)", "超时时间 (ms)")}>
                    <NumberField
                      allowEmpty
                      value={timeoutMs()}
                      min={100}
                      step={1000}
                      suffix="ms"
                      placeholder="10000"
                      onChange={(val) => timeoutMs.set(val)}
                    />
                  </Field>
                  <Field label={L("Max output chars", "最大输出字符数")}>
                    <NumberField
                      allowEmpty
                      value={maxOutputChars()}
                      min={100}
                      step={1000}
                      placeholder="8000"
                      onChange={(val) => maxOutputChars.set(val)}
                    />
                  </Field>
                </View>
              </View>
            </AdvancedSection>
          </View>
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
