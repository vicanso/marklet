import { View } from "nsh";
import { L } from "../../lib/i18n";
import { Button, Field, Input, Segmented, Textarea } from "../../ui";

export function ToolIdentityFields(props: {
  displayName: string;
  name: string;
  description: string;
  onDisplayNameChange: (val: string) => void;
  onNameChange: (val: string) => void;
  onDescriptionChange: (val: string) => void;
}) {
  return (
    <View style={{ gap: 12 }}>
      <View style={{ flexDirection: "row", gap: 10 }}>
        <View style={{ flex: 1 }}>
          <Field label={L("Display Name (optional)", "显示名称（可选）")}>
            <Input
              testID="tool-display-name-input"
              value={props.displayName}
              placeholder={L("e.g. Query Service Logs", "例如：查询服务日志")}
              onChange={props.onDisplayNameChange}
            />
          </Field>
        </View>
        <View style={{ flex: 1 }}>
          <Field label={L("Tool ID", "工具标识 (ID)")} required>
            <Input
              testID="tool-name-input"
              value={props.name}
              placeholder="query_logs"
              onChange={props.onNameChange}
            />
          </Field>
        </View>
      </View>

      <Field label={L("Description", "功能说明")}>
        <Input
          testID="tool-desc-input"
          value={props.description}
          placeholder={L(
            "What this tool does and when the workflow should call it",
            "描述工具用途，供工作流与大模型理解何时调用",
          )}
          onChange={props.onDescriptionChange}
        />
      </Field>
    </View>
  );
}

export function ToolBashBasicFields(props: {
  sourceMode: "command" | "code";
  quickCommand: string;
  command: string;
  code: string;
  argsText: string;
  onSourceModeChange: (val: "command" | "code") => void;
  onQuickCommandChange: (val: string) => void;
  onParseQuickCommand: () => void;
  onCommandChange: (val: string) => void;
  onCodeChange: (val: string) => void;
  onArgsTextChange: (val: string) => void;
}) {
  return (
    <View style={{ gap: 10 }}>
      <Field label={L("Source", "脚本来源")}>
        <Segmented
          size="small"
          fill
          value={props.sourceMode}
          options={[
            {
              value: "command",
              label: L("Command", "可执行命令"),
              testID: "tool-bash-mode-command",
            },
            {
              value: "code",
              label: L("Inline script", "内联脚本"),
              testID: "tool-bash-mode-code",
            },
          ]}
          onChange={props.onSourceModeChange}
        />
      </Field>

      <If
        when={props.sourceMode === "code"}
        else={
          <>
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
                  value={props.quickCommand}
                  placeholder={L(
                    'my-cli "quoted arg" --json --limit {{limit}}',
                    'my-cli "含空格参数" --json --limit {{limit}}',
                  )}
                  onChange={props.onQuickCommandChange}
                  onSubmit={props.onParseQuickCommand}
                  style={{ flex: 1 }}
                />
                <Button
                  size="sm"
                  variant="secondary"
                  label={L("Parse", "解析填充")}
                  testID="tool-parse-cmd-btn"
                  onPress={props.onParseQuickCommand}
                />
              </View>
            </Field>

            <Field label={L("Executable Command", "可执行命令")} required>
              <Input
                testID="tool-command-input"
                value={props.command}
                placeholder="/usr/local/bin/my-cli"
                onChange={props.onCommandChange}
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
                value={props.argsText}
                monospace
                minHeight={78}
                placeholder={"--format\njson\n--limit\n{{limit}}"}
                onChange={props.onArgsTextChange}
              />
            </Field>
          </>
        }
      >
        <>
          <Field
            label={L("Inline Shell Script", "内联 Shell 脚本")}
            description={L(
              "Runs via `sh -c` without line-splitting. Pass variables as $1, $2… from Positional Arguments below or via {{param}}.",
              "完整保留多行脚本并以 `sh -c` 执行；可通过下方位置参数传 $1、$2…，或使用 {{param}}。",
            )}
            required
          >
            <Textarea
              testID="tool-bash-code-input"
              value={props.code}
              monospace
              minHeight={160}
              placeholder={'target_dir="$1"\ngit -C "$target_dir" status'}
              onChange={props.onCodeChange}
            />
          </Field>

          <Field label={L("Shell (optional)", "解释器（可选）")}>
            <Input
              testID="tool-bash-shell-input"
              value={props.command}
              placeholder="/bin/sh"
              onChange={props.onCommandChange}
            />
          </Field>

          <Field
            label={L(
              "Positional Arguments ($1, $2, … — one per line)",
              "位置参数（$1、$2…，每行一个，可选）",
            )}
            description={L(
              "Use {{param}} or {{param?}} to pass arguments safely as $1, $2…",
              "动态传参请写成 {{param}} 或可选 {{param?}}，避免手动拼接脚本字符串。",
            )}
          >
            <Textarea
              testID="tool-args-input"
              value={props.argsText}
              monospace
              minHeight={64}
              placeholder={"{{dir}}"}
              onChange={props.onArgsTextChange}
            />
          </Field>
        </>
      </If>
    </View>
  );
}
