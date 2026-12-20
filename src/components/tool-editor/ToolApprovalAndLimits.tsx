import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import type { ToolConfig } from "../../store/types";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Input,
  NumberField,
  Segmented,
  Switch,
} from "../../ui";

export function ToolTypeSegmented(props: {
  value: ToolConfig["type"];
  onChange: (next: ToolConfig["type"]) => void;
}) {
  return (
    <Segmented
      size="small"
      value={props.value}
      options={[
        { value: "bash", label: L("Bash", "本地命令"), testID: "tool-type-bash" },
        { value: "http", label: "HTTP", testID: "tool-type-http" },
        { value: "sql", label: "SQL", testID: "tool-type-sql" },
        { value: "ts", label: "TypeScript", testID: "tool-type-ts" },
      ]}
      onChange={props.onChange}
    />
  );
}

export function ToolDialogFooter(props: {
  errorMsg: string | null;
  saving: boolean;
  onCancel: () => void;
  onSave: () => void;
}) {
  return (
    <>
      <If when={Boolean(props.errorMsg)}>
        <Text style={{ fontSize: 12.5, color: colors.danger }}>{props.errorMsg!}</Text>
      </If>
      <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
        <Button variant="ghost" label={L("Cancel", "取消")} onPress={props.onCancel} />
        <Button
          variant="primary"
          icon="save"
          label={L("Save Tool", "保存工具")}
          loading={props.saving}
          testID="tool-save-btn"
          onPress={props.onSave}
        />
      </View>
    </>
  );
}

export function ToolApprovalSwitchRow(props: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  approvalTimeout?: string;
  onApprovalTimeoutChange?: (val: string) => void;
  showSideEffect?: boolean;
  sideEffect?: boolean;
  onSideEffectChange?: (checked: boolean) => void;
}) {
  return (
    <View
      style={{
        gap: 12,
        padding: 12,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.025),
      }}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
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
          checked={props.checked}
          onChange={props.onChange}
        />
      </View>
      <If when={props.checked}>
        <Field
          label={L("Approval wait timeout (optional)", "审批等待超时（可选）")}
          description={L(
            "Defaults to 24h (max 7d). Examples: 30m, 4h, 3d.",
            "默认等待 24h，最长 7d。例如：30m、4h、3d。",
          )}
        >
          <Input
            testID="tool-approval-timeout-input"
            value={props.approvalTimeout ?? ""}
            placeholder="24h"
            onChange={(val) => props.onApprovalTimeoutChange?.(val)}
          />
        </Field>
      </If>
      <If when={Boolean(props.showSideEffect)}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingTop: 10,
            borderTopWidth: 1,
            borderTopColor: cardEdge(),
          }}
        >
          <View style={{ flex: 1, paddingRight: 12, gap: 2 }}>
            <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
              {L("External side effects", "声明外部副作用")}
            </Text>
            <Text style={{ fontSize: 12, color: colors.muted }}>
              {L(
                "Mark as mutating external files, repos, or state even without approval (refused unmocked in tests, intercepted in evals, guarded on recovery).",
                "标记后会修改外部文件、仓库或状态，即使无需审批也会在测试中禁止实跑、评估中自动拦截、恢复时安全中止。",
              )}
            </Text>
          </View>
          <Switch
            testID="tool-side-effect-switch"
            checked={Boolean(props.sideEffect)}
            onChange={(val) => props.onSideEffectChange?.(val)}
          />
        </View>
      </If>
    </View>
  );
}

export function ToolExecutionLimitsFields(props: {
  showCwd?: boolean;
  cwd?: string;
  onCwdChange?: (val: string) => void;
  timeoutMs: number | null;
  maxOutputChars: number | null;
  onTimeoutChange: (val: number | null) => void;
  onMaxOutputCharsChange: (val: number | null) => void;
}) {
  return (
    <View style={{ gap: 14 }}>
      <If when={Boolean(props.showCwd)}>
        <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
          <Input
            value={props.cwd ?? ""}
            placeholder={L("Workspace root", "默认当前工作区目录")}
            onChange={(val) => props.onCwdChange?.(val)}
          />
        </Field>
      </If>
      <View style={{ flexDirection: "row", gap: 16, flexWrap: "wrap" }}>
        <Field label={L("Timeout (ms)", "超时时间 (ms)")}>
          <NumberField
            allowEmpty
            value={props.timeoutMs}
            min={100}
            step={1000}
            suffix="ms"
            placeholder="10000"
            onChange={props.onTimeoutChange}
          />
        </Field>
        <Field label={L("Max output chars", "最大输出字符数")}>
          <NumberField
            allowEmpty
            value={props.maxOutputChars}
            min={100}
            step={1000}
            placeholder="8000"
            onChange={props.onMaxOutputCharsChange}
          />
        </Field>
      </View>
    </View>
  );
}

export function resolveInitialToolDraft(
  init: import("../../store/types").ToolConfig | null,
  defaultSqlConn: string | null,
) {
  const defaultCode =
    "export default async function (input: Record<string, unknown>, ctx) {\n  return { ok: true, input };\n}\n";
  const defaultSchema = {
    type: "object",
    properties: {},
    additionalProperties: false,
  } as Record<string, unknown>;
  if (!init) {
    return {
      toolType: "bash" as const,
      displayName: "",
      name: "",
      description: "",
      bashSourceMode: "command" as const,
      command: "",
      bashCode: "",
      argsText: "",
      cwd: "",
      httpConnection: null as string | null,
      method: "GET" as string | null,
      url: "",
      headersText: "",
      bodyText: "",
      sqlConnection: defaultSqlConn,
      sqlQuery: "",
      tsRuntime: "sandbox" as const,
      tsSourceMode: "script" as const,
      tsScript: "",
      tsCode: defaultCode,
      tsConnections: [] as string[],
      tsEnvText: "",
      tsAllowedHostsText: "",
      hasExplicitParams: false,
      schemaObj: defaultSchema,
      outputSchemaText: "",
      timeoutMs: 10000,
      maxOutputChars: 8000,
      requireApproval: false,
      sideEffect: false,
      approvalTimeout: "",
    };
  }
  const explicit =
    init.parameters && typeof init.parameters === "object" ? init.parameters : null;
  const formatKv = (rec: Record<string, string> | undefined, sep: ":" | "=") =>
    rec
      ? Object.entries(rec)
          .map(([k, v]) => (sep === ":" ? `${k}: ${v}` : `${k}=${v}`))
          .join("\n")
      : "";
  return {
    toolType:
      init.type === "http" || init.type === "ts" || init.type === "sql"
        ? init.type
        : ("bash" as const),
    displayName: init.display_name ?? "",
    name: init.name,
    description: init.description ?? "",
    bashSourceMode:
      init.type === "bash" && Boolean(init.code && init.code.trim())
        ? ("code" as const)
        : ("command" as const),
    command: init.command ?? "",
    bashCode: init.type === "bash" ? (init.code ?? "") : "",
    argsText: (init.args ?? []).join("\n"),
    cwd: init.cwd ?? "",
    httpConnection: init.type === "http" ? (init.connection ?? null) : null,
    method: init.method ?? "GET",
    url: init.url ?? "",
    headersText: formatKv(init.headers, ":"),
    bodyText:
      init.body !== undefined && init.body !== null ? JSON.stringify(init.body, null, 2) : "",
    sqlConnection: init.type === "sql" ? (init.connection ?? null) : null,
    sqlQuery: init.query ?? "",
    tsRuntime: init.runtime === "host" ? ("host" as const) : ("sandbox" as const),
    tsSourceMode: Boolean(init.code && init.code.trim()) ? ("code" as const) : ("script" as const),
    tsScript: init.script ?? "",
    tsCode: init.code ?? defaultCode,
    tsConnections: [...(init.connections ?? [])],
    tsEnvText: formatKv(init.env, "="),
    tsAllowedHostsText: (init.allowed_hosts ?? []).join("\n"),
    hasExplicitParams: Boolean(explicit),
    schemaObj: (explicit ?? defaultSchema) as Record<string, unknown>,
    outputSchemaText:
      init.output_schema && typeof init.output_schema === "object"
        ? JSON.stringify(init.output_schema, null, 2)
        : "",
    timeoutMs: init.timeout_ms ?? 10000,
    maxOutputChars: init.max_output_chars ?? 8000,
    requireApproval: Boolean(init.require_approval),
    sideEffect: Boolean(init.side_effect),
    approvalTimeout: init.approval_timeout ?? "",
  };
}
