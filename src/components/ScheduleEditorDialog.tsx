import { batch, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { formatKeyValueLines, parseKeyValueLines, suggestToolNameFromCommand } from "../lib/shellSplit";
import { createWorkflow, type EditableWorkflowDoc } from "../lib/workflowDocument";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  TsRuntime,
  UnifiedToolInfo,
} from "../store/types";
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
import {
  isMultiRuleSchedule,
  scheduleApiToModel,
  ScheduleEditor,
  scheduleModelToApiSpec,
  type WorkflowScheduleModel,
} from "./ScheduleEditor";

const DEFAULT_TS_TEMPLATE =
  "export default async function (input: Record<string, unknown>, ctx) {\n  return { ok: true, at: new Date().toISOString(), input };\n}\n";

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

export type ScriptTarget = "bash" | "ts" | "tool";

export function ScheduleEditorDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const id = signal("");
  const idTouched = signal(false);
  const name = signal("");
  const description = signal("");
  const scheduleModel = signal<WorkflowScheduleModel>(scheduleApiToModel("every 5m", true));
  const enabled = signal(true);

  const target = signal<ScriptTarget>("bash");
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
    const availableTools = untracked(() => store.catalog.tools());

    batch(() => {
      errorMsg.set(null);
      id.set("");
      idTouched.set(false);
      name.set("");
      description.set("");
      scheduleModel.set(scheduleApiToModel("every 5m", true));
      enabled.set(true);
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
    });
  });

  const handleTargetChange = (next: ScriptTarget) => {
    const firstTool = untracked(() => store.catalog.tools()[0]);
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
    const def = untracked(() => store.catalog.tools().find((t) => t.name === picked));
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

    const curSchedule = scheduleModel();
    if (curSchedule.rules && isMultiRuleSchedule(curSchedule)) {
      const rules = curSchedule.rules ?? [];
      if (rules.length === 0 || rules.some((r) => !r.expression.trim())) {
        errorMsg.set(L("Every schedule rule must have a valid interval or cron expression.", "每条分时段规则都必须填写有效的间隔或 Cron 表达式。"));
        return;
      }
    } else if (!curSchedule.expression.trim()) {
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
    const effectiveTimeout =
      Number.isFinite(parsedTimeout) && parsedTimeout >= 100 ? parsedTimeout : 60000;
    const effectiveMaxChars =
      Number.isFinite(parsedMaxChars) && parsedMaxChars >= 100 ? parsedMaxChars : 16000;
    const parsedEnv =
      curTarget === "bash" || (curTarget === "ts" && tsRuntime() === "host")
        ? parseKeyValueLines(envText(), "=")
        : {};

    saving.set(true);
    try {
      let stepToolName = trimmedId;
      if (curTarget === "bash") {
        await store.catalog.upsertTool({
          name: trimmedId,
          display_name: name().trim() || undefined,
          type: "bash",
          description: description().trim() || `Scheduled bash script ${trimmedId}`,
          command: "/bin/sh",
          args: bashSourceMode() === "code" ? ["-c", bashCommand()] : [bashScript().trim()],
          cwd: cwd().trim() || undefined,
          env: Object.keys(parsedEnv).length > 0 ? parsedEnv : undefined,
          timeout_ms: effectiveTimeout,
          max_output_chars: effectiveMaxChars,
          require_approval: false,
          source_file: "config/tools/scheduled-scripts.yaml",
        });
      } else if (curTarget === "ts") {
        await store.catalog.upsertTool({
          name: trimmedId,
          display_name: name().trim() || undefined,
          type: "ts",
          description: description().trim() || `Scheduled TypeScript script ${trimmedId}`,
          runtime: tsRuntime(),
          script: tsSourceMode() === "script" ? tsScript().trim() : undefined,
          code: tsSourceMode() === "code" ? tsCode() : undefined,
          cwd: tsRuntime() === "host" && cwd().trim() ? cwd().trim() : undefined,
          env:
            tsRuntime() === "host" && Object.keys(parsedEnv).length > 0 ? parsedEnv : undefined,
          timeout_ms: effectiveTimeout,
          max_output_chars: effectiveMaxChars,
          require_approval: false,
          source_file: "config/tools/scheduled-scripts.yaml",
        });
      } else {
        stepToolName = toolName()!.trim();
      }

      const wfDoc: EditableWorkflowDoc = {
        name: trimmedId,
        description: (description().trim() || name().trim()),
        model: "",
        max_tool_steps: 5,
        max_workflow_steps: 50,
        schedule: { ...curSchedule, enabled: enabled() },
        token_budget: null,
        triggers: [],
        input_schema: null,
        output_schema: null,
        steps: [
          {
            id: "run",
            type: "tool",
            tool: stepToolName,
            args:
              (curTarget === "ts" || curTarget === "tool") && Object.keys(parsedArgs).length > 0
                ? parsedArgs
                : undefined,
            terminal: true,
          },
        ],
        prompts: {},
      };
      const { markdown } = createWorkflow({ kind: "document", doc: wfDoc });
      await store.workflows.create(trimmedId, markdown);
      await store.catalog.refreshSchedules();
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
      title={L("New scheduled script", "新建定时脚本")}
      description={L(
        "Creates a tool in config/tools/scheduled-scripts.yaml (for Bash/TS) and a scheduled workflow in workflows/.",
        "为 Bash / TypeScript 在 config/tools/scheduled-scripts.yaml 中生成工具，并在 workflows/ 下生成对应的定时工作流。",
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
                      const shouldAuto = !untracked(() => idTouched());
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
                <Field label={L("Script / Workflow ID", "脚本 / 工作流 ID")} required>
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
                placeholder={L("What this scheduled script does", "简述该定时脚本的用途")}
                onChange={(val) => description.set(val)}
              />
            </Field>

            <Field
              label={L("Schedule", "触发计划")}
              required
            >
              <ScheduleEditor
                value={scheduleModel()}
                onChange={(next) => scheduleModel.set({ ...next, enabled: enabled() })}
                showInputOverride={false}
                previewFetcher={(sched, count) => store.catalog.previewSchedule(sched, count)}
                expressionTestID="sched-expression-input"
              />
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
                    {L("Skips overlapping runs automatically; you can still run it manually anytime.", "默认自动跳过重叠周期，暂停或启用均可随时手动运行。")}
                  </Text>
                </View>
                <Switch
                  testID="sched-enabled-switch"
                  checked={enabled()}
                  onChange={(val) => {
                    batch(() => {
                      enabled.set(val);
                      scheduleModel.update((prev) => ({ ...prev, enabled: val }));
                    });
                  }}
                />
              </View>
            </View>

            <Field label={L("Execution Target", "执行类型")} required>
              <Segmented
                fill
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
                    fill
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
                        fill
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
                        fill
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
                  searchable={store.catalog.tools().length > 5}
                  placeholder={L("Choose a tool…", "选择一个工具…")}
                  items={store.catalog.tools().map((t) => ({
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
