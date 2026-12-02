import { batch, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { formatKeyValueLines, parseKeyValueLines, suggestToolNameFromCommand } from "../lib/shellSplit";
import { getTools, upsertScheduledJob } from "../store/appStore";
import type { ScheduledJobConfig, ScheduledJobTarget, TsRuntime, UnifiedToolInfo } from "../store/types";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Input,
  ModalDialog,
  Segmented,
  SelectField,
  Switch,
  Textarea,
} from "../ui";

const DEFAULT_TS_TEMPLATE =
  "export default async function (input: Record<string, unknown>, ctx) {\n  return { ok: true, at: new Date().toISOString(), input };\n}\n";

interface SchedulePresetChip {
  label: string;
  expr: string;
  testID: string;
}

function starterArgsForTool(tool: UnifiedToolInfo | undefined): string {
  const schema = tool?.parameters as
    | {
        properties?: Record<string, { type?: string; default?: unknown; enum?: unknown[] }>;
      }
    | undefined;
  if (!schema?.properties || typeof schema.properties !== "object") {
    return "{}";
  }
  const obj: Record<string, unknown> = {};
  for (const [k, def] of Object.entries(schema.properties)) {
    if (def?.default !== undefined) {
      obj[k] = def.default;
    } else if (Array.isArray(def?.enum) && def.enum.length > 0) {
      obj[k] = def.enum[0];
    } else if (def?.type === "boolean") {
      obj[k] = false;
    } else if (def?.type === "integer" || def?.type === "number") {
      obj[k] = 0;
    } else if (def?.type === "array") {
      obj[k] = [];
    } else if (def?.type === "object") {
      obj[k] = {};
    } else {
      obj[k] = "";
    }
  }
  return JSON.stringify(obj, null, 2);
}

export function ScheduleEditorDialog(props: {
  open: boolean;
  initial: ScheduledJobConfig | null;
  onOpenChange: (open: boolean) => void;
}) {
  const id = signal("");
  const idTouched = signal(false);
  const name = signal("");
  const description = signal("");
  const scheduleExpr = signal("every 5m");
  const enabled = signal(true);
  const allowOverlap = signal(false);

  const target = signal<ScheduledJobTarget>("bash");
  const bashSourceMode = signal<"code" | "script">("code");
  const bashCommand = signal("");
  const bashScript = signal("");

  const tsRuntime = signal<TsRuntime>("sandbox");
  const tsSourceMode = signal<"code" | "script">("code");
  const tsCode = signal(DEFAULT_TS_TEMPLATE);
  const tsScript = signal("");

  const toolName = signal<string | null>(null);
  const argsText = signal("{}");

  const cwd = signal("");
  const envText = signal("");
  const timeoutMs = signal("60000");
  const maxOutputChars = signal("16000");

  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    const availableTools = untracked(() => getTools());

    batch(() => {
      errorMsg.set(null);
      if (init) {
        id.set(init.id);
        idTouched.set(true);
        name.set(init.name ?? "");
        description.set(init.description ?? "");
        scheduleExpr.set(init.schedule);
        enabled.set(init.enabled);
        allowOverlap.set(Boolean(init.allow_overlap));
        target.set(init.target);

        const hasBashScript = init.target === "bash" && Boolean(init.script && init.script.trim());
        bashSourceMode.set(hasBashScript ? "script" : "code");
        bashCommand.set(init.target === "bash" ? (init.command ?? "") : "");
        bashScript.set(init.target === "bash" ? (init.script ?? "") : "");

        tsRuntime.set(init.runtime === "host" ? "host" : "sandbox");
        const hasTsScript = init.target === "ts" && Boolean(init.script && init.script.trim());
        tsSourceMode.set(hasTsScript ? "script" : "code");
        tsCode.set(init.target === "ts" && init.code ? init.code : DEFAULT_TS_TEMPLATE);
        tsScript.set(init.target === "ts" ? (init.script ?? "") : "");

        toolName.set(init.tool_name ?? availableTools[0]?.name ?? null);
        argsText.set(
          init.args && Object.keys(init.args).length > 0 ? JSON.stringify(init.args, null, 2) : "{}",
        );
        cwd.set(init.cwd ?? "");
        envText.set(formatKeyValueLines(init.env, "="));
        timeoutMs.set(String(init.timeout_ms ?? 60000));
        maxOutputChars.set(String(init.max_output_chars ?? 16000));
      } else {
        id.set("");
        idTouched.set(false);
        name.set("");
        description.set("");
        scheduleExpr.set("every 5m");
        enabled.set(true);
        allowOverlap.set(false);
        target.set("bash");
        bashSourceMode.set("code");
        bashCommand.set("");
        bashScript.set("");
        tsRuntime.set("sandbox");
        tsSourceMode.set("code");
        tsCode.set(DEFAULT_TS_TEMPLATE);
        tsScript.set("");
        toolName.set(availableTools[0]?.name ?? null);
        argsText.set("{}");
        cwd.set("");
        envText.set("");
        timeoutMs.set("60000");
        maxOutputChars.set("16000");
      }
    });
  });

  const schedulePresets = (): SchedulePresetChip[] => [
    { label: L("1m", "每1分钟"), expr: "every 1m", testID: "sched-preset-1m" },
    { label: L("5m", "每5分钟"), expr: "every 5m", testID: "sched-preset-5m" },
    { label: L("30m", "每30分钟"), expr: "every 30m", testID: "sched-preset-30m" },
    { label: L("1h", "每小时"), expr: "every 1h", testID: "sched-preset-1h" },
    { label: L("Daily 09:00", "每天9点"), expr: "0 9 * * *", testID: "sched-preset-daily" },
    { label: L("Weekdays 09:00", "工作日9点"), expr: "0 9 * * 1-5", testID: "sched-preset-weekday" },
  ];

  const handleTargetChange = (next: ScheduledJobTarget) => {
    const firstTool = untracked(() => getTools()[0]);
    batch(() => {
      target.set(next);
      errorMsg.set(null);
      if (next === "tool" && !untracked(() => toolName()) && firstTool) {
        toolName.set(firstTool.name);
        const curArgs = untracked(() => argsText()).trim();
        if (!curArgs || curArgs === "{}") {
          argsText.set(starterArgsForTool(firstTool));
        }
      }
    });
  };

  const handleSelectTool = (picked: string | null) => {
    const prevArgs = untracked(() => argsText()).trim();
    const def = untracked(() => getTools().find((t) => t.name === picked));
    batch(() => {
      toolName.set(picked);
      if (!prevArgs || prevArgs === "{}") {
        argsText.set(starterArgsForTool(def));
      }
    });
  };

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);

    const trimmedId = id().trim();
    if (!trimmedId) {
      errorMsg.set(L("Task ID is required.", "请填写任务 ID。"));
      return;
    }
    if (!/^[a-z0-9_.-]+$/.test(trimmedId) || trimmedId.length > 64) {
      errorMsg.set(
        L(
          "Task ID must be 1–64 chars using lowercase letters, digits, _, ., or -.",
          "任务 ID 须为 1–64 位小写字母、数字、下划线、点号或连字符。",
        ),
      );
      return;
    }

    const trimmedExpr = scheduleExpr().trim();
    if (!trimmedExpr) {
      errorMsg.set(L("Schedule expression is required.", "请填写定时周期或 Cron 表达式。"));
      return;
    }

    const curTarget = target();
    let parsedArgs: Record<string, unknown> = {};
    if (curTarget === "ts" || curTarget === "tool") {
      const rawArgs = argsText().trim();
      if (rawArgs) {
        try {
          const parsed = JSON.parse(rawArgs) as unknown;
          if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
            errorMsg.set(L("Arguments must be a valid JSON object.", "输入参数必须是有效的 JSON 对象。"));
            return;
          }
          parsedArgs = parsed as Record<string, unknown>;
        } catch (err) {
          errorMsg.set(
            L(
              `Invalid arguments JSON: ${err instanceof Error ? err.message : String(err)}`,
              `输入参数 JSON 格式无效：${err instanceof Error ? err.message : String(err)}`,
            ),
          );
          return;
        }
      }
    }

    if (curTarget === "bash") {
      if (bashSourceMode() === "code" && !bashCommand().trim()) {
        errorMsg.set(L("Inline shell script is required.", "请填写 Shell 脚本内容。"));
        return;
      }
      if (bashSourceMode() === "script" && !bashScript().trim()) {
        errorMsg.set(L("Shell script file path is required.", "请填写 Shell 脚本文件路径。"));
        return;
      }
    } else if (curTarget === "ts") {
      if (tsSourceMode() === "code" && !tsCode().trim()) {
        errorMsg.set(L("Inline TypeScript code is required.", "请填写内联 TypeScript 代码。"));
        return;
      }
      if (tsSourceMode() === "script" && !tsScript().trim()) {
        errorMsg.set(L("TypeScript script file path is required.", "请填写 TypeScript 脚本路径。"));
        return;
      }
    } else if (!toolName()?.trim()) {
      errorMsg.set(L("Please select a registered tool to invoke.", "请选择要定时执行的工具或 MCP 工具。"));
      return;
    }

    const parsedTimeout = Number.parseInt(timeoutMs().trim(), 10);
    const parsedMaxChars = Number.parseInt(maxOutputChars().trim(), 10);
    const parsedEnv =
      curTarget === "bash" || (curTarget === "ts" && tsRuntime() === "host")
        ? parseKeyValueLines(envText(), "=")
        : {};

    const payload: ScheduledJobConfig = {
      id: trimmedId,
      name: name().trim() || undefined,
      description: description().trim() || undefined,
      schedule: trimmedExpr,
      enabled: enabled(),
      allow_overlap: allowOverlap(),
      target: curTarget,
      command: curTarget === "bash" && bashSourceMode() === "code" ? bashCommand() : undefined,
      script:
        curTarget === "bash" && bashSourceMode() === "script"
          ? bashScript().trim()
          : curTarget === "ts" && tsSourceMode() === "script"
            ? tsScript().trim()
            : undefined,
      code: curTarget === "ts" && tsSourceMode() === "code" ? tsCode() : undefined,
      runtime: curTarget === "ts" ? tsRuntime() : undefined,
      tool_name: curTarget === "tool" ? (toolName() ?? undefined) : undefined,
      args: curTarget === "ts" || curTarget === "tool" ? parsedArgs : {},
      cwd:
        (curTarget === "bash" || (curTarget === "ts" && tsRuntime() === "host")) && cwd().trim()
          ? cwd().trim()
          : undefined,
      env: Object.keys(parsedEnv).length > 0 ? parsedEnv : undefined,
      timeout_ms: Number.isFinite(parsedTimeout) && parsedTimeout >= 100 ? parsedTimeout : 60000,
      max_output_chars: Number.isFinite(parsedMaxChars) && parsedMaxChars > 0 ? parsedMaxChars : 16000,
    };

    saving.set(true);
    try {
      await upsertScheduledJob(payload, props.initial?.id);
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
      testID="schedule-editor-dialog"
      width={620}
      title={
        props.initial
          ? L(`Edit Scheduled Task: ${props.initial.id}`, `编辑定时任务：${props.initial.id}`)
          : L("New Scheduled Task", "新建定时任务")
      }
      description={L(
        "Schedule Bash scripts, TypeScript scripts (Sandbox/Host), or registered Tools & MCP calls in config/schedules.yaml.",
        "配置周期或 Cron 定时执行的 Shell 脚本、TypeScript 脚本（沙箱/宿主）或已注册工具/MCP，自动保存至 config/schedules.yaml。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <Scroll style={{ maxHeight: 490 }}>
          <View style={{ gap: 14, paddingRight: 4 }}>
            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 1 }}>
                <Field label={L("Display Name (optional)", "任务名称（可选）")}>
                  <Input
                    testID="sched-name-input"
                    value={name()}
                    placeholder={L("Daily report sync", "每日报表同步")}
                    onChange={(val) => {
                      const shouldAuto = !props.initial && !untracked(() => idTouched());
                      batch(() => {
                        name.set(val);
                        if (shouldAuto) {
                          id.set(suggestToolNameFromCommand(val));
                        }
                      });
                    }}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field label={L("Task ID", "任务标识 ID")} required>
                  <Input
                    testID="sched-id-input"
                    value={id()}
                    placeholder="daily_report_sync"
                    onChange={(val) => {
                      batch(() => {
                        idTouched.set(true);
                        id.set(val);
                      });
                    }}
                  />
                </Field>
              </View>
            </View>

            <Field label={L("Description (optional)", "说明（可选）")}>
              <Input
                testID="sched-description-input"
                value={description()}
                placeholder={L("What this scheduled task does", "简述该定时任务的用途")}
                onChange={(val) => description.set(val)}
              />
            </Field>

            <Field
              label={L("Schedule Expression", "触发周期 / Cron 表达式")}
              description={L(
                "Supports intervals (`every 30s`, `every 5m`, `every 1h`) or 5-field Cron (`min hour dom mon dow`, local timezone).",
                "支持固定间隔（如 `every 30s`、`every 5m`、`every 1h`）或 5 段式本地时区 Cron（分 时 日 月 周）。",
              )}
              required
            >
              <View style={{ gap: 8 }}>
                <Input
                  testID="sched-expression-input"
                  value={scheduleExpr()}
                  placeholder="every 5m or 0 9 * * 1-5"
                  onChange={(val) => scheduleExpr.set(val)}
                />
                <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
                  <Each of={schedulePresets()} key={(p) => p.testID}>
                    {(preset) => (
                      <Button
                        size="sm"
                        variant={scheduleExpr().trim() === preset().expr ? "primary" : "outline"}
                        label={preset().label}
                        testID={preset().testID}
                        onPress={() => scheduleExpr.set(preset().expr)}
                      />
                    )}
                  </Each>
                </View>
              </View>
            </Field>

            <View
              style={{
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: alpha(colors.text, 0.025),
                padding: 12,
                gap: 10,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                    {L("Enable automatic schedule", "启用自动定时触发")}
                  </Text>
                  <Text style={{ fontSize: 12, color: colors.muted }}>
                    {L("When paused, you can still trigger it manually.", "暂停后不会自动触发，但仍可手动点击立即运行。")}
                  </Text>
                </View>
                <Switch
                  testID="sched-enabled-switch"
                  checked={enabled()}
                  onChange={(val) => enabled.set(val)}
                />
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                    {L("Allow concurrent runs", "允许并发重叠执行")}
                  </Text>
                  <Text style={{ fontSize: 12, color: colors.muted }}>
                    {L("By default, skips a tick if the previous run is still active.", "默认若上一次任务仍在运行则跳过本次周期。")}
                  </Text>
                </View>
                <Switch
                  testID="sched-overlap-switch"
                  checked={allowOverlap()}
                  onChange={(val) => allowOverlap.set(val)}
                />
              </View>
            </View>

            <Field label={L("Execution Target", "执行类型")} required>
              <Segmented
                value={target()}
                options={[
                  { value: "bash", label: L("Bash / Shell", "Shell 脚本"), testID: "sched-target-bash" },
                  { value: "ts", label: "TypeScript", testID: "sched-target-ts" },
                  { value: "tool", label: L("Registered Tool / MCP", "已有工具 / MCP"), testID: "sched-target-tool" },
                ]}
                onChange={handleTargetChange}
              />
            </Field>

            <If when={target() === "bash"}>
              <View style={{ gap: 12 }}>
                <Field label={L("Script Source", "脚本来源")}>
                  <Segmented
                    size="small"
                    value={bashSourceMode()}
                    options={[
                      { value: "code", label: L("Inline script", "内联脚本"), testID: "sched-bash-mode-code" },
                      { value: "script", label: L("Script file", "脚本文件"), testID: "sched-bash-mode-script" },
                    ]}
                    onChange={(m) => bashSourceMode.set(m)}
                  />
                </Field>

                <If
                  when={bashSourceMode() === "code"}
                  else={
                    <Field
                      label={L("Shell Script Path", "Shell 脚本文件路径")}
                      description={L("Relative to workspace root or absolute path (e.g. ./scripts/sync.sh).", "支持工作区相对路径或绝对路径，如 ./scripts/sync.sh。")}
                      required
                    >
                      <Input
                        testID="sched-bash-script"
                        value={bashScript()}
                        placeholder="./scripts/daily_sync.sh"
                        onChange={(val) => bashScript.set(val)}
                      />
                    </Field>
                  }
                >
                  <Field
                    label={L("Inline Bash Script", "内联 Shell 脚本")}
                    description={L("Executed via `/bin/bash -c` in workspace directory.", "将在工作区目录下通过 `/bin/bash -c` 执行。")}
                    required
                  >
                    <Textarea
                      testID="sched-bash-command"
                      value={bashCommand()}
                      monospace
                      minHeight={110}
                      placeholder={"set -euo pipefail\necho \"hello_from_schedule\""}
                      onChange={(val) => bashCommand.set(val)}
                    />
                  </Field>
                </If>
              </View>
            </If>

            <If when={target() === "ts"}>
              <View style={{ gap: 12 }}>
                <View style={{ flexDirection: "row", gap: 10 }}>
                  <View style={{ flex: 1 }}>
                    <Field label={L("Runtime", "运行环境")}>
                      <Segmented
                        size="small"
                        value={tsRuntime()}
                        options={[
                          { value: "sandbox", label: L("Sandbox (QuickJS)", "沙箱 (QuickJS)"), testID: "sched-ts-runtime-sandbox" },
                          { value: "host", label: L("Host (Bun/Node)", "宿主 (Bun/Node)"), testID: "sched-ts-runtime-host" },
                        ]}
                        onChange={(r) => tsRuntime.set(r)}
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1 }}>
                    <Field label={L("Code Source", "代码来源")}>
                      <Segmented
                        size="small"
                        value={tsSourceMode()}
                        options={[
                          { value: "code", label: L("Inline code", "内联代码"), testID: "sched-ts-mode-code" },
                          { value: "script", label: L("Script file", "脚本文件"), testID: "sched-ts-mode-script" },
                        ]}
                        onChange={(m) => tsSourceMode.set(m)}
                      />
                    </Field>
                  </View>
                </View>

                <If
                  when={tsSourceMode() === "code"}
                  else={
                    <Field
                      label={L("TypeScript File Path", "TypeScript 脚本路径")}
                      description={L("Relative to workspace or absolute path exporting `export default async function (input, ctx)`.", "相对于工作区或绝对路径的 .ts 文件，默认导出函数接收 `(input, ctx)`。")}
                      required
                    >
                      <Input
                        testID="sched-ts-script"
                        value={tsScript()}
                        placeholder="./scripts/cron_job.ts"
                        onChange={(val) => tsScript.set(val)}
                      />
                    </Field>
                  }
                >
                  <Field label={L("TypeScript Code", "TypeScript 代码")} required>
                    <Textarea
                      testID="sched-ts-code"
                      value={tsCode()}
                      monospace
                      minHeight={130}
                      onChange={(val) => tsCode.set(val)}
                    />
                  </Field>
                </If>
              </View>
            </If>

            <If when={target() === "tool"}>
              <Field label={L("Select Registered Tool or MCP", "选择已注册工具 / MCP")} required>
                <SelectField
                  testID="sched-tool-select"
                  value={toolName()}
                  placeholder={L("Choose a tool…", "选择一个工具…")}
                  items={getTools().map((t) => ({
                    value: t.name,
                    title: t.display_name ? `${t.display_name} (${t.name})` : t.name,
                  }))}
                  onChange={handleSelectTool}
                />
              </Field>
            </If>

            <If when={target() === "ts" || target() === "tool"}>
              <Field
                label={L("Input Arguments (JSON)", "输入参数（JSON 对象）")}
                description={L("Passed as `input` to TypeScript scripts or arguments to the selected tool.", "作为 TypeScript 的 `input` 参数或工具调用参数。")}
              >
                <Textarea
                  testID="sched-args-json"
                  value={argsText()}
                  monospace
                  minHeight={82}
                  placeholder="{}"
                  onChange={(val) => argsText.set(val)}
                />
              </Field>
            </If>

            <If when={target() === "bash" || (target() === "ts" && tsRuntime() === "host")}>
              <View style={{ gap: 12 }}>
                <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
                  <Input
                    testID="sched-cwd-input"
                    value={cwd()}
                    placeholder={L("Workspace root", "默认当前工作区根目录")}
                    onChange={(val) => cwd.set(val)}
                  />
                </Field>
                <Field
                  label={L("Environment Variables & Secrets (KEY=VALUE per line)", "环境变量与密钥（每行一条 KEY=VALUE）")}
                  description={L(
                    "Reference secrets using ${SECRET_KEY}; matched secret values are automatically redacted in run outputs.",
                    "支持通过 ${SECRET_KEY} 引用凭据库密钥，执行输出中的密钥值会自动脱敏。",
                  )}
                >
                  <Textarea
                    testID="sched-env-input"
                    value={envText()}
                    monospace
                    minHeight={68}
                    placeholder={"WECOM_WEBHOOK=${WECOM_WEBHOOK}"}
                    onChange={(val) => envText.set(val)}
                  />
                </Field>
              </View>
            </If>

            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 1 }}>
                <Field label={L("Timeout (ms)", "超时时间 (ms)")}>
                  <Input
                    testID="sched-timeout-input"
                    value={timeoutMs()}
                    onChange={(val) => timeoutMs.set(val)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field label={L("Max output chars", "最大输出字符数")}>
                  <Input
                    testID="sched-max-output-input"
                    value={maxOutputChars()}
                    onChange={(val) => maxOutputChars.set(val)}
                  />
                </Field>
              </View>
            </View>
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
            label={L("Save Task", "保存定时任务")}
            loading={saving()}
            testID="sched-save-btn"
            onPress={() => void handleSave()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
