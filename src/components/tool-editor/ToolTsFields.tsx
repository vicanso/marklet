import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import {
  colors,
  Field,
  Input,
  Segmented,
  Textarea,
  ToggleChip,
  ToggleChipGroup,
} from "../../ui";

export function parseAllowedHostsText(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of text.split(/[\r\n,]+/)) {
    const trimmed = part.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

export function ToolTsBasicFields(props: {
  runtime: "sandbox" | "host";
  sourceMode: "script" | "code";
  script: string;
  code: string;
  onRuntimeChange: (v: "sandbox" | "host") => void;
  onSourceModeChange: (v: "script" | "code") => void;
  onScriptChange: (v: string) => void;
  onCodeChange: (v: string) => void;
}) {
  return (
    <View style={{ gap: 12 }}>
      <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10, flexWrap: "wrap" }}>
        <View style={{ flex: 1, minWidth: 210 }}>
          <Field
            label={L("Execution Runtime", "执行运行时")}
            description={L(
              "Sandbox uses QuickJS with allowlisted HTTP fetch & ctx.env; Host runs Bun/Node with local APIs.",
              "Sandbox 为内嵌 QuickJS 沙箱（支持白名单 fetch 与 ctx.env）；Host 调用本地 Bun/Node 进程。",
            )}
          >
            <Segmented
              size="small"
              fill
              value={props.runtime}
              options={[
                {
                  value: "sandbox",
                  label: L("Sandbox (QuickJS)", "沙箱 (QuickJS)"),
                  testID: "tool-ts-runtime-sandbox",
                },
                {
                  value: "host",
                  label: L("Host (Bun / Node)", "宿主 (Bun / Node)"),
                  testID: "tool-ts-runtime-host",
                },
              ]}
              onChange={props.onRuntimeChange}
            />
          </Field>
        </View>
        <View style={{ flex: 1, minWidth: 200 }}>
          <Field label={L("Source", "源码来源")}>
            <Segmented
              size="small"
              fill
              value={props.sourceMode}
              options={[
                {
                  value: "script",
                  label: L("Script file (.ts)", "脚本文件 (.ts)"),
                  testID: "tool-ts-source-script",
                },
                {
                  value: "code",
                  label: L("Inline code", "内联代码"),
                  testID: "tool-ts-source-code",
                },
              ]}
              onChange={props.onSourceModeChange}
            />
          </Field>
        </View>
      </View>

      <If
        when={props.sourceMode === "script"}
        else={
          <Field
            label={L(
              "Inline TypeScript (export default async function)",
              "内联 TypeScript 代码（导出 export default）",
            )}
            required
          >
            <Textarea
              testID="tool-ts-code-input"
              value={props.code}
              monospace
              minHeight={130}
              onChange={props.onCodeChange}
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
            value={props.script}
            placeholder="./scripts/my_tool.ts"
            onChange={props.onScriptChange}
          />
        </Field>
      </If>
    </View>
  );
}

export function ToolTsAdvancedFields(props: {
  runtime: "sandbox" | "host";
  envText: string;
  allowedHostsText: string;
  workspaceAllowedHosts: string[];
  onEnvTextChange: (v: string) => void;
  onAllowedHostsTextChange: (v: string) => void;
}) {
  const selectedHosts = () => parseAllowedHostsText(props.allowedHostsText);

  const toggleWorkspaceHost = (host: string, pressed: boolean) => {
    const cur = selectedHosts();
    const next = pressed
      ? (cur.includes(host) ? cur : [...cur, host])
      : cur.filter((h) => h !== host);
    props.onAllowedHostsTextChange(next.join("\n"));
  };

  return (
    <View style={{ gap: 12 }}>
      <Field
        label={L("Environment & Secrets (KEY=VALUE per line)", "环境变量与密钥（每行一条 KEY=VALUE）")}
        description={L(
          "Reference secrets as API_KEY=${MY_API_KEY}; exposed via ctx.env and redacted automatically in outputs.",
          "支持引用密钥如 API_KEY=${MY_API_KEY}；通过 ctx.env 注入并在执行输出中自动脱敏。",
        )}
      >
        <Textarea
          testID="tool-ts-env-input"
          value={props.envText}
          monospace
          minHeight={64}
          placeholder={"WECOM_CHAT_ID=${MARKLET_WECOM_CHAT_ID}\nAPI_KEY=${MY_API_KEY}"}
          onChange={props.onEnvTextChange}
        />
      </Field>

      <If when={props.runtime === "sandbox"}>
        <View style={{ gap: 6 }}>
          <Field
            label={L(
              "Allowed HTTP Hosts (optional subset, one per line)",
              "允许访问的 HTTP 域名（可选子集，每行一条）",
            )}
            description={L(
              "Leave empty to inherit the workspace sandbox allowlist. When specified, requests must match both this list and the workspace allowlist.",
              "留空表示继承工作区沙箱白名单；填写后将与工作区白名单取交集进一步收窄权限。",
            )}
          >
            <Textarea
              testID="tool-ts-allowed-hosts-input"
              value={props.allowedHostsText}
              monospace
              minHeight={56}
              placeholder={"api.github.com\n*.weixin.qq.com"}
              onChange={props.onAllowedHostsTextChange}
            />
          </Field>

          <If
            when={props.workspaceAllowedHosts.length > 0}
            else={
              <Text style={{ fontSize: 12, color: colors.warn }}>
                {L(
                  "Workspace sandbox allowlist is currently empty; outbound fetch is blocked until configured in Tools & MCP.",
                  "当前工作区沙箱域名白名单为空，外网 fetch 将被默认拒绝，请先在「工具与 MCP」页配置。",
                )}
              </Text>
            }
          >
            <View style={{ gap: 4 }}>
              <Text style={{ fontSize: 11.5, color: colors.faint }}>
                {L(
                  "Quick-select from workspace allowlist:",
                  "从工作区白名单快速选择子集：",
                )}
              </Text>
              <ToggleChipGroup>
                <Each of={props.workspaceAllowedHosts} key={(h) => h}>
                  {(host) => (
                    <ToggleChip
                      size="xs"
                      monospace
                      showCheck
                      testID={`tool-ts-host-chip-${host()}`}
                      label={host()}
                      pressed={selectedHosts().includes(host())}
                      onChange={(pressed) => toggleWorkspaceHost(host(), pressed)}
                    />
                  )}
                </Each>
              </ToggleChipGroup>
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}
