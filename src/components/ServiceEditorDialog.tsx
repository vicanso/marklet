import { batch, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { L } from "../lib/i18n";
import { formatKeyValueLines, parseKeyValueLines, suggestToolNameFromCommand } from "../lib/shellSplit";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { ManagedServiceConfig, ServiceRestartPolicy } from "../store/types";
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
  Switch,
  Textarea,
} from "../ui";

export function ServiceEditorDialog(props: {
  open: boolean;
  initial: ManagedServiceConfig | null;
  onOpenChange: (open: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const id = signal("");
  const idTouched = signal(false);
  const name = signal("");
  const description = signal("");
  const enabled = signal(true);

  const sourceMode = signal<"code" | "script">("code");
  const command = signal("");
  const script = signal("");
  const stopCommand = signal("");
  const cwd = signal("");
  const envText = signal("");
  const restartPolicy = signal<ServiceRestartPolicy>("never");
  const stopTimeoutMs = signal("3000");

  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;

    batch(() => {
      errorMsg.set(null);
      if (init) {
        id.set(init.id);
        idTouched.set(true);
        name.set(init.name ?? "");
        description.set(init.description ?? "");
        enabled.set(init.enabled);
        const hasScript = Boolean(init.script && init.script.trim());
        sourceMode.set(hasScript ? "script" : "code");
        command.set(init.command ?? "");
        script.set(init.script ?? "");
        stopCommand.set(init.stop_command ?? "");
        cwd.set(init.cwd ?? "");
        envText.set(formatKeyValueLines(init.env, "="));
        restartPolicy.set(init.restart_policy ?? "never");
        stopTimeoutMs.set(String(init.stop_timeout_ms ?? 3000));
      } else {
        id.set("");
        idTouched.set(false);
        name.set("");
        description.set("");
        enabled.set(true);
        sourceMode.set("code");
        command.set("");
        script.set("");
        stopCommand.set("");
        cwd.set("");
        envText.set("");
        restartPolicy.set("never");
        stopTimeoutMs.set("3000");
      }
    });
  });

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);

    const trimmedId = id().trim();
    if (!trimmedId) {
      errorMsg.set(L("Service ID is required.", "请填写服务标识 ID。"));
      return;
    }
    if (!/^[a-z0-9_.-]+$/.test(trimmedId) || trimmedId.length > 64) {
      errorMsg.set(
        L(
          "Service ID must be 1–64 chars using lowercase letters, digits, _, ., or -.",
          "服务 ID 须为 1–64 位小写字母、数字、下划线、点号或连字符。",
        ),
      );
      return;
    }

    if (sourceMode() === "code" && !command().trim()) {
      errorMsg.set(L("Inline startup script is required.", "请填写启动脚本内容。"));
      return;
    }
    if (sourceMode() === "script" && !script().trim()) {
      errorMsg.set(L("Script file path is required.", "请填写启动脚本文件路径。"));
      return;
    }

    const parsedTimeout = Number.parseInt(stopTimeoutMs().trim(), 10);
    const parsedEnv = parseKeyValueLines(envText(), "=");

    const payload: ManagedServiceConfig = {
      id: trimmedId,
      name: name().trim() || undefined,
      description: description().trim() || undefined,
      enabled: enabled(),
      command: sourceMode() === "code" ? command() : undefined,
      script: sourceMode() === "script" ? script().trim() : undefined,
      stop_command: stopCommand().trim() || undefined,
      cwd: cwd().trim() || undefined,
      env: Object.keys(parsedEnv).length > 0 ? parsedEnv : undefined,
      restart_policy: restartPolicy(),
      stop_timeout_ms:
        Number.isFinite(parsedTimeout) && parsedTimeout >= 100 && parsedTimeout <= 30000
          ? parsedTimeout
          : 3000,
    };

    saving.set(true);
    try {
      await store.catalog.upsertManagedService(payload, props.initial?.id);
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
      testID="service-editor-dialog"
      width={600}
      title={
        props.initial
          ? L(`Edit Background Service: ${props.initial.id}`, `编辑后台服务：${props.initial.id}`)
          : L("New Background Service", "新建后台服务")
      }
      description={L(
        "Long-running local processes supervised by Marklet and stopped cleanly when Marklet exits (stored in config/schedules.yaml).",
        "由 Marklet 托管运行的本地后台服务，可在应用启动时自动运行并在退出时优雅清理进程组（配置存入 config/schedules.yaml）。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <Scroll style={{ maxHeight: 490 }}>
          <View style={{ gap: 14, paddingRight: 4 }}>
            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 1 }}>
                <Field label={L("Display Name (optional)", "服务名称（可选）")}>
                  <Input
                    testID="service-name-input"
                    value={name()}
                    placeholder={L("Local Webhook Tunnel", "本地回调隧道")}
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
                <Field label={L("Service ID", "服务标识 ID")} required>
                  <Input
                    testID="service-id-input"
                    value={id()}
                    placeholder="local_webhook_tunnel"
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
                testID="service-description-input"
                value={description()}
                placeholder={L("Runs alongside Marklet while open", "在 Marklet 运行期间持续在后台保持运行")}
                onChange={(val) => description.set(val)}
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
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
              }}
            >
              <View style={{ flex: 1, gap: 2 }}>
                <Text style={{ fontSize: 13.5, fontWeight: "500", color: colors.text }}>
                  {L("Auto-start on launch & stop on quit", "随应用自动启动，退出时自动停止")}
                </Text>
                <Text style={{ fontSize: 12, color: colors.muted }}>
                  {L(
                    "Turn off to keep configured for manual Start / Stop control only.",
                    "关闭后仅保留配置供手动点击启动或停止。",
                  )}
                </Text>
              </View>
              <Switch
                testID="service-enabled-switch"
                checked={enabled()}
                onChange={(val) => enabled.set(val)}
              />
            </View>

            <Field label={L("Script Source", "启动脚本来源")} required>
              <Segmented
                size="small"
                fill
                value={sourceMode()}
                options={[
                  { value: "code", label: L("Inline script", "内联脚本"), testID: "service-mode-code" },
                  { value: "script", label: L("Script file", "脚本文件"), testID: "service-mode-script" },
                ]}
                onChange={(m) => sourceMode.set(m)}
              />
            </Field>

            <If
              when={sourceMode() === "code"}
              else={
                <Field
                  label={L("Startup Script File Path", "启动脚本路径")}
                  description={L(
                    "Workspace-relative or absolute path to a long-running executable/script.",
                    "相对于工作区或绝对路径的后台可执行脚本。",
                  )}
                  required
                >
                  <Input
                    testID="service-script-input"
                    value={script()}
                    placeholder="./scripts/start_proxy.sh"
                    onChange={(val) => script.set(val)}
                  />
                </Field>
              }
            >
              <Field
                label={L("Inline Startup Script", "内联启动脚本")}
                description={L(
                  "Runs via `/bin/bash -c` inside its own process group. Logs stream automatically.",
                  "在独立进程组中通过 `/bin/bash -c` 启动并实时采集标准输出/错误日志。",
                )}
                required
              >
                <Textarea
                  testID="service-command-input"
                  value={command()}
                  monospace
                  minHeight={104}
                  placeholder={"exec python3 -m http.server 8787"}
                  onChange={(val) => command.set(val)}
                />
              </Field>
            </If>

            <Field
              label={L("Custom Stop Command (optional)", "自定义停止命令（可选）")}
              description={L(
                "Leave blank to automatically terminate the entire process group with SIGTERM → SIGKILL.",
                "留空则退出或停止时自动向整个进程组发送 SIGTERM → SIGKILL 清理子进程；如需先执行清理钩子或停止后台守护进程可在此填写。",
              )}
            >
              <Textarea
                testID="service-stop-command-input"
                value={stopCommand()}
                monospace
                minHeight={62}
                placeholder={"# e.g. ./scripts/stop_proxy.sh"}
                onChange={(val) => stopCommand.set(val)}
              />
            </Field>

            <Field label={L("Crash Restart Policy", "异常退出重启策略")}>
              <Segmented
                size="small"
                fill
                value={restartPolicy()}
                options={[
                  { value: "never", label: L("Never", "不自动重启"), testID: "service-restart-never" },
                  { value: "on_failure", label: L("On failure", "异常退出重启"), testID: "service-restart-on-failure" },
                  { value: "always", label: L("Always", "总是保持重启"), testID: "service-restart-always" },
                ]}
                onChange={(p) => restartPolicy.set(p)}
              />
            </Field>

            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 2 }}>
                <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
                  <Input
                    testID="service-cwd-input"
                    value={cwd()}
                    placeholder={L("Workspace root", "默认当前工作区根目录")}
                    onChange={(val) => cwd.set(val)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field label={L("Stop Timeout (ms)", "停止等待超时 (ms)")}>
                  <Input
                    testID="service-stop-timeout-input"
                    value={stopTimeoutMs()}
                    onChange={(val) => stopTimeoutMs.set(val)}
                  />
                </Field>
              </View>
            </View>

            <Field
              label={L("Environment Variables & Secrets (KEY=VALUE per line)", "环境变量与密钥（每行一条 KEY=VALUE）")}
              description={L(
                "Supports ${SECRET_KEY} references; resolved secret values are redacted in live logs.",
                "支持 ${SECRET_KEY} 引用安全凭据库密钥，实时日志会自动脱敏。",
              )}
            >
              <Textarea
                testID="service-env-input"
                value={envText()}
                monospace
                minHeight={68}
                placeholder={"PORT=8787\nAUTH_TOKEN=${MY_SECRET_TOKEN}"}
                onChange={(val) => envText.set(val)}
              />
            </Field>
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
            label={L("Save Service", "保存后台服务")}
            loading={saving()}
            testID="service-save-btn"
            onPress={() => void handleSave()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
