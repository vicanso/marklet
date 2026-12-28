import { effect, Scroll, signal, View } from "nsh";
import { L } from "../lib/i18n";
import {
  splitCommandLine,
  suggestToolNameFromCommand,
} from "../lib/shellSplit";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { ToolConfig } from "../store/types";
import { supportsSideEffectToggle } from "../pages/tools/toolRegistryUtils";
import { AdvancedSection, ModalDialog } from "../ui";
import {
  resolveInitialToolDraft,
  ToolApprovalSwitchRow,
  ToolDialogFooter,
  ToolExecutionLimitsFields,
  ToolTypeSegmented,
} from "./tool-editor/ToolApprovalAndLimits";
import { ToolBashBasicFields, ToolIdentityFields } from "./tool-editor/ToolBashFields";
import {
  buildValidatedToolPayload,
  detectToolTemplateParams,
  switchToolParamSchemaMode,
} from "./tool-editor/toolPayloadHelpers";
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
import { ToolHttpBasicFields, ToolSqlBasicFields } from "./tool-editor/ToolSqlAndHttpFields";
import { ToolTsAdvancedFields, ToolTsBasicFields } from "./tool-editor/ToolTsFields";
import { countToolAdvancedConfig, inferClientToolParameters } from "./workflow-builder/helpers";

export {
  type ParamRow,
  rowsFromSchema,
  rowsToSchema,
  schemaRequiresJsonMode,
  type ToolArrayItemType,
  type ToolParamType,
};

export function ToolEditorDialog(props: {
  open: boolean;
  initial: ToolConfig | null;
  onOpenChange: (open: boolean) => void;
  onSaved?: (toolName: string, isNew: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const toolType = signal<ToolConfig["type"]>("bash");
  const displayName = signal("");
  const name = signal("");
  const description = signal("");

  const bashSourceMode = signal<"command" | "code">("command");
  const quickCommand = signal("");
  const command = signal("");
  const bashCode = signal("");
  const argsText = signal("");
  const cwd = signal("");

  const httpConnection = signal<string | null>(null);
  const method = signal<string | null>("GET");
  const url = signal("");
  const headersText = signal("");
  const bodyText = signal("");

  const sqlConnection = signal<string | null>(null);
  const sqlQuery = signal("");

  const tsRuntime = signal<"sandbox" | "host">("sandbox");
  const tsSourceMode = signal<"script" | "code">("script");
  const tsScript = signal("");
  const tsCode = signal("");
  const tsConnections = signal<string[]>([]);
  const tsEnvText = signal("");
  const tsAllowedHostsText = signal("");
  const paramMode = signal<"form" | "json">("form");
  const hasExplicitParams = signal(false);
  const baseSchema = signal<Record<string, unknown> | null>(null);
  const params = signal<ParamRow[]>([]);
  const schemaText = signal(
    '{\n  "type": "object",\n  "properties": {},\n  "additionalProperties": false\n}',
  );
  const outputSchemaText = signal("");
  const timeoutMs = signal<number | null>(10000);
  const maxOutputChars = signal<number | null>(8000);
  const requireApproval = signal(false);
  const sideEffect = signal(false);
  const approvalTimeout = signal("");
  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  const sqlConnections = () => store.catalog.connections().filter((c) => c.kind === "sql");
  const httpConnections = () => store.catalog.connections().filter((c) => c.kind === "http");

  effect(() => {
    if (!props.open) return;
    void store.panels.fetchMarkletEnvDts();
    errorMsg.set(null);
    quickCommand.set("");
    const next = resolveInitialToolDraft(props.initial, sqlConnections()[0]?.name ?? null);
    toolType.set(next.toolType);
    displayName.set(next.displayName);
    name.set(next.name);
    description.set(next.description);
    bashSourceMode.set(next.bashSourceMode);
    command.set(next.command);
    bashCode.set(next.bashCode);
    argsText.set(next.argsText);
    cwd.set(next.cwd);
    httpConnection.set(next.httpConnection);
    method.set(next.method);
    url.set(next.url);
    headersText.set(next.headersText);
    bodyText.set(next.bodyText);
    sqlConnection.set(next.sqlConnection);
    sqlQuery.set(next.sqlQuery);
    tsRuntime.set(next.tsRuntime);
    tsSourceMode.set(next.tsSourceMode);
    tsScript.set(next.tsScript);
    tsCode.set(next.tsCode);
    tsConnections.set(next.tsConnections);
    tsEnvText.set(next.tsEnvText);
    tsAllowedHostsText.set(next.tsAllowedHostsText);
    hasExplicitParams.set(next.hasExplicitParams);
    baseSchema.set(next.schemaObj);
    paramMode.set(schemaRequiresJsonMode(next.schemaObj) ? "json" : "form");
    params.set(rowsFromSchema(next.schemaObj));
    schemaText.set(JSON.stringify(next.schemaObj, null, 2));
    outputSchemaText.set(next.outputSchemaText);
    timeoutMs.set(next.timeoutMs);
    maxOutputChars.set(next.maxOutputChars);
    requireApproval.set(next.requireApproval);
    sideEffect.set(next.sideEffect);
    approvalTimeout.set(next.approvalTimeout);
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
    detectToolTemplateParams({
      toolType: toolType(),
      bashSourceMode: bashSourceMode(),
      command: command(),
      bashCode: bashCode(),
      argsText: argsText(),
      cwd: cwd(),
      url: url(),
      headersText: headersText(),
      bodyText: bodyText(),
      sqlQuery: sqlQuery(),
    });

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
    const res = switchToolParamSchemaMode({
      nextMode,
      params: params(),
      baseSchema: baseSchema(),
      schemaText: schemaText(),
    });
    if (res.error) {
      errorMsg.set(res.error);
      return;
    }
    hasExplicitParams.set(true);
    if (res.schemaText !== undefined) schemaText.set(res.schemaText);
    if (res.baseSchema !== undefined) baseSchema.set(res.baseSchema);
    if (res.params !== undefined) params.set(res.params);
    paramMode.set(res.mode);
  };

  const updateParamRow = (id: number, patch: Partial<ParamRow>) => {
    hasExplicitParams.set(true);
    params.update((prev) => prev.map((r) => (r.id === id ? { ...r, ...patch } : r)));
  };

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);
    const { payload, error } = buildValidatedToolPayload({
      toolType: toolType(),
      displayName: displayName(),
      name: name(),
      description: description(),
      bashSourceMode: bashSourceMode(),
      command: command(),
      bashCode: bashCode(),
      argsText: argsText(),
      cwd: cwd(),
      httpConnection: httpConnection(),
      method: method(),
      url: url(),
      headersText: headersText(),
      bodyText: bodyText(),
      sqlConnection: sqlConnection(),
      sqlQuery: sqlQuery(),
      tsRuntime: tsRuntime(),
      tsSourceMode: tsSourceMode(),
      tsScript: tsScript(),
      tsCode: tsCode(),
      tsConnections: tsConnections(),
      tsEnvText: tsEnvText(),
      tsAllowedHostsText: tsAllowedHostsText(),
      paramMode: paramMode(),
      hasExplicitParams: hasExplicitParams(),
      baseSchema: baseSchema(),
      params: params(),
      schemaText: schemaText(),
      outputSchemaText: outputSchemaText(),
      timeoutMs: timeoutMs(),
      maxOutputChars: maxOutputChars(),
      requireApproval: requireApproval(),
      sideEffect: sideEffect(),
      approvalTimeout: approvalTimeout(),
    });
    if (!payload) {
      errorMsg.set(error ?? L("Invalid tool configuration.", "工具配置无效。"));
      return;
    }

    saving.set(true);
    try {
      await store.catalog.upsertTool(payload, props.initial?.name);
      props.onSaved?.(payload.name, !props.initial);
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
      allowedHostsText: tsAllowedHostsText(),
      hasExplicitParams: hasExplicitParams() || params().length > 0,
      outputSchemaText: outputSchemaText(),
      toolType: toolType(),
      tsRuntime: tsRuntime(),
    });

  const inferredParamsJson = () =>
    JSON.stringify(
      inferClientToolParameters({
        toolType: toolType(),
        codeText: bashSourceMode() === "code" ? bashCode() : "",
        argsLines: argsText()
          .split(/\r?\n/)
          .map((line) => line.trimEnd())
          .filter((line) => line.length > 0),
        url: url(),
        headersText: headersText(),
        bodyText: bodyText(),
        queryText: sqlQuery(),
      }),
      null,
      2,
    );

  return (
    <ModalDialog
      open={props.open}
      testID="tool-editor-dialog"
      width={620}
      title={
        props.initial
          ? L(`Edit Tool: ${props.initial.name}`, `编辑工具：${props.initial.name}`)
          : L("New Tool", "新建工具")
      }
      description={L(
        "Configure a Bash, HTTP, SQL, or TypeScript tool and save straight into config/tools.yaml.",
        "配置本地命令、HTTP 接口、SQL 查询或 TypeScript 工具，保存后立即写入 config/tools.yaml 并生效。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <ToolTypeSegmented
          value={toolType()}
          onChange={(v) => {
            toolType.set(v);
            if (v === "sql" && !sqlConnection()) {
              sqlConnection.set(sqlConnections()[0]?.name ?? null);
            }
          }}
        />

        <Scroll style={{ maxHeight: 490 }}>
          <View style={{ gap: 12, paddingRight: 4 }}>
            <ToolIdentityFields
              displayName={displayName()}
              name={name()}
              description={description()}
              onDisplayNameChange={(val) => displayName.set(val)}
              onNameChange={(val) => name.set(val)}
              onDescriptionChange={(val) => description.set(val)}
            />

            <If when={toolType() === "bash"}>
              <ToolBashBasicFields
                sourceMode={bashSourceMode()}
                quickCommand={quickCommand()}
                command={command()}
                code={bashCode()}
                argsText={argsText()}
                onSourceModeChange={(v) => bashSourceMode.set(v)}
                onQuickCommandChange={(v) => quickCommand.set(v)}
                onParseQuickCommand={handleParseQuickCommand}
                onCommandChange={(v) => command.set(v)}
                onCodeChange={(v) => bashCode.set(v)}
                onArgsTextChange={(v) => argsText.set(v)}
              />
            </If>

            <If when={toolType() === "http"}>
              <ToolHttpBasicFields
                httpConnection={httpConnection()}
                httpConnections={httpConnections()}
                method={method()}
                url={url()}
                headersText={headersText()}
                bodyText={bodyText()}
                onHttpConnectionChange={(v) => httpConnection.set(v)}
                onMethodChange={(v) => method.set(v)}
                onUrlChange={(v) => url.set(v)}
                onHeadersTextChange={(v) => headersText.set(v)}
                onBodyTextChange={(v) => bodyText.set(v)}
              />
            </If>

            <If when={toolType() === "sql"}>
              <ToolSqlBasicFields
                sqlConnection={sqlConnection()}
                query={sqlQuery()}
                sqlConnections={sqlConnections()}
                onSqlConnectionChange={(v) => sqlConnection.set(v)}
                onQueryChange={(v) => sqlQuery.set(v)}
              />
            </If>

            <If when={toolType() === "ts"}>
              <ToolTsBasicFields
                runtime={tsRuntime()}
                sourceMode={tsSourceMode()}
                script={tsScript()}
                code={tsCode()}
                selectedConnections={tsConnections()}
                workspaceConnections={store.catalog.connections()}
                typeDefinitions={store.panels.markletEnvDts()}
                onRuntimeChange={(v) => tsRuntime.set(v)}
                onSourceModeChange={(v) => tsSourceMode.set(v)}
                onScriptChange={(v) => tsScript.set(v)}
                onCodeChange={(v) => tsCode.set(v)}
                onToggleConnection={(connName, checked) =>
                  tsConnections.update((prev) =>
                    checked
                      ? prev.includes(connName)
                        ? prev
                        : [...prev, connName]
                      : prev.filter((c) => c !== connName),
                  )
                }
              />
            </If>

            <ToolApprovalSwitchRow
              checked={requireApproval()}
              onChange={(val) => requireApproval.set(val)}
              approvalTimeout={approvalTimeout()}
              onApprovalTimeoutChange={(val) => approvalTimeout.set(val)}
              showSideEffect={supportsSideEffectToggle(toolType()) || sideEffect()}
              sideEffect={sideEffect()}
              onSideEffectChange={(val) => sideEffect.set(val)}
            />

            <AdvancedSection
              testID="tool-advanced-section"
              configuredCount={toolAdvancedCount()}
              resetKey={`${props.open ? 1 : 0}:${props.initial?.name ?? "__new__"}`}
            >
              <View style={{ gap: 14 }}>
                <If when={toolType() === "ts"}>
                  <ToolTsAdvancedFields
                    runtime={tsRuntime()}
                    envText={tsEnvText()}
                    allowedHostsText={tsAllowedHostsText()}
                    workspaceAllowedHosts={store.catalog.sandboxAllowedHosts()}
                    onEnvTextChange={(val) => tsEnvText.set(val)}
                    onAllowedHostsTextChange={(val) => tsAllowedHostsText.set(val)}
                  />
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
                  onRemoveParamRow={(id) =>
                    params.update((prev) => prev.filter((p) => p.id !== id))
                  }
                  onAddParamRow={() => {
                    hasExplicitParams.set(true);
                    params.update((prev) => [...prev, allocateParamRow()]);
                  }}
                  onOutputSchemaTextChange={(val) => outputSchemaText.set(val)}
                />

                <ToolExecutionLimitsFields
                  showCwd={toolType() === "bash" || (toolType() === "ts" && tsRuntime() === "host")}
                  cwd={cwd()}
                  onCwdChange={(val) => cwd.set(val)}
                  timeoutMs={timeoutMs()}
                  maxOutputChars={maxOutputChars()}
                  onTimeoutChange={(val) => timeoutMs.set(val)}
                  onMaxOutputCharsChange={(val) => maxOutputChars.set(val)}
                />
              </View>
            </AdvancedSection>
          </View>
        </Scroll>

        <ToolDialogFooter
          errorMsg={errorMsg()}
          saving={saving()}
          onCancel={() => props.onOpenChange(false)}
          onSave={() => void handleSave()}
        />
      </View>
    </ModalDialog>
  );
}
