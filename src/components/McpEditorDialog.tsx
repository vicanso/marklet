import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import {
  formatKeyValueLines,
  parseKeyValueLines,
  splitCommandLine,
  suggestToolNameFromCommand,
} from "../lib/shellSplit";
import { useWorkbenchStore } from "../store/workbenchStore";
import type { McpServerConfig } from "../store/types";
import {
  Button,
  colors,
  Field,
  Input,
  ModalDialog,
  Segmented,
  Textarea,
} from "../ui";

export function McpEditorDialog(props: {
  open: boolean;
  initial: McpServerConfig | null;
  onOpenChange: (open: boolean) => void;
  onSaved?: (serverName: string, isNew: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const sectionTab = signal<"connection" | "options">("connection");
  const name = signal("");
  const transport = signal<"stdio" | "streamable_http">("stdio");
  const quickCommand = signal("");
  const command = signal("");
  const argsText = signal("");
  const cwd = signal("");
  const envText = signal("");
  const url = signal("");
  const headersText = signal("");
  const approvalToolsText = signal("");
  const timeoutMs = signal("15000");
  const maxOutputChars = signal("32000");

  const errorMsg = signal<string | null>(null);
  const saving = signal(false);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    sectionTab.set("connection");
    errorMsg.set(null);
    quickCommand.set("");

    if (init) {
      name.set(init.name);
      transport.set(init.transport);
      command.set(init.command ?? "");
      argsText.set((init.args ?? []).join("\n"));
      cwd.set(init.cwd ?? "");
      envText.set(formatKeyValueLines(init.env, "="));
      url.set(init.url ?? "");
      headersText.set(formatKeyValueLines(init.headers, ":"));
      approvalToolsText.set((init.require_approval_tools ?? []).join(", "));
      timeoutMs.set(String(init.timeout_ms ?? 15000));
      maxOutputChars.set(String(init.max_output_chars ?? 32000));
    } else {
      name.set("");
      transport.set("stdio");
      command.set("");
      argsText.set("");
      cwd.set("");
      envText.set("");
      url.set("");
      headersText.set("");
      approvalToolsText.set("");
      timeoutMs.set("15000");
      maxOutputChars.set("32000");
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

  const handleSave = async () => {
    if (saving()) return;
    errorMsg.set(null);

    const serverName = name().trim();
    if (!serverName) {
      errorMsg.set(L("Server name is required.", "请输入 MCP 服务名称。"));
      sectionTab.set("connection");
      return;
    }
    if (!/^[a-z0-9_.-]+$/.test(serverName)) {
      errorMsg.set(L("Server name may only contain lowercase letters, digits, _, ., and -.", "服务名称仅支持小写字母、数字、下划线、点号与连字符。"));
      sectionTab.set("connection");
      return;
    }

    const parsedTimeout = Number.parseInt(timeoutMs().trim(), 10);
    const parsedMaxChars = Number.parseInt(maxOutputChars().trim(), 10);
    const rawHttpUrl = url().trim();
    const normalizedHttpUrl = rawHttpUrl
      ? rawHttpUrl.includes("://")
        ? rawHttpUrl
        : `http://${rawHttpUrl}`
      : undefined;
    const approvalList = approvalToolsText()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);

    const payload: McpServerConfig = {
      name: serverName,
      transport: transport(),
      command: transport() === "stdio" ? command().trim() || undefined : undefined,
      args:
        transport() === "stdio"
          ? argsText()
              .split(/\r?\n/)
              .map((line) => line.trimEnd())
              .filter((line) => line.length > 0)
          : undefined,
      cwd: transport() === "stdio" && cwd().trim() ? cwd().trim() : undefined,
      env: transport() === "stdio" ? parseKeyValueLines(envText(), "=") : undefined,
      url: transport() === "streamable_http" ? normalizedHttpUrl : undefined,
      headers: transport() === "streamable_http" ? parseKeyValueLines(headersText(), ":") : undefined,
      require_approval_tools: approvalList,
      ...(props.initial?.tool_output_schemas
        ? { tool_output_schemas: props.initial.tool_output_schemas }
        : {}),
      timeout_ms: Number.isFinite(parsedTimeout) && parsedTimeout >= 100 ? parsedTimeout : 15000,
      max_output_chars: Number.isFinite(parsedMaxChars) && parsedMaxChars >= 200 ? parsedMaxChars : 32000,
      ...(props.initial?.refresh_interval_secs !== undefined
        ? { refresh_interval_secs: props.initial.refresh_interval_secs }
        : {}),
    };

    if (payload.transport === "stdio" && !payload.command) {
      errorMsg.set(L("Command is required for Stdio MCP servers.", "Stdio 传输模式必须填写启动命令。"));
      sectionTab.set("connection");
      return;
    }
    if (payload.transport === "streamable_http" && !payload.url) {
      errorMsg.set(L("URL is required for Streamable HTTP MCP servers.", "Streamable HTTP 模式必须填写服务地址。"));
      sectionTab.set("connection");
      return;
    }

    saving.set(true);
    try {
      await store.catalog.upsertMcpServer(payload, props.initial?.name);
      props.onSaved?.(serverName, !props.initial);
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
      testID="mcp-editor-dialog"
      width={580}
      title={
        props.initial
          ? L(`Edit MCP Server: ${props.initial.name}`, `编辑 MCP 服务：${props.initial.name}`)
          : L("Add MCP Server", "添加 MCP 服务")
      }
      description={L(
        "Connect a Stdio subprocess or Streamable HTTP MCP server; tools are discovered automatically.",
        "接入 Stdio 子进程或 Streamable HTTP 协议的 MCP 服务，保存后将自动连接并注册工具。",
      )}
      onOpenChange={(open) => props.onOpenChange(open)}
    >
      <View style={{ gap: 14 }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Segmented
            size="small"
            value={sectionTab()}
            options={[
              { value: "connection", label: L("Connection", "连接配置"), testID: "mcp-editor-tab-connection" },
              { value: "options", label: L("Environment & Approval", "环境与审批"), testID: "mcp-editor-tab-options" },
            ]}
            onChange={(v) => sectionTab.set(v)}
          />
          <If when={sectionTab() === "connection"}>
            <Segmented
              size="small"
              value={transport()}
              options={[
                { value: "stdio", label: "Stdio" },
                { value: "streamable_http", label: "HTTP" },
              ]}
              onChange={(v) => transport.set(v)}
            />
          </If>
        </View>

        <Scroll style={{ maxHeight: 460 }}>
          <If
            when={sectionTab() === "connection"}
            else={
              <View style={{ gap: 12, paddingRight: 4 }}>
                <If when={transport() === "stdio"}>
                  <>
                    <Field label={L("Working Directory (optional)", "工作目录（可选）")}>
                      <Input
                        value={cwd()}
                        placeholder={L("Defaults to active workspace directory", "默认使用当前工作区目录")}
                        onChange={(val) => cwd.set(val)}
                      />
                    </Field>
                    <Field label={L("Environment Variables (KEY=VALUE per line)", "环境变量（每行 KEY=VALUE）")}>
                      <Textarea
                        value={envText()}
                        monospace
                        minHeight={84}
                        placeholder="API_TOKEN=${API_TOKEN}"
                        onChange={(val) => envText.set(val)}
                      />
                    </Field>
                  </>
                </If>

                <Field
                  label={L("Approval-required tools (comma-separated)", "需人工审批的工具名（英文逗号分隔）")}
                  description={L(
                    "You can also toggle approval per tool directly from the Tools list.",
                    "保存后也可以在工具列表中对每个 MCP 工具一键切换审批开关。",
                  )}
                >
                  <Input
                    value={approvalToolsText()}
                    placeholder="issue_refund, restart_service"
                    onChange={(val) => approvalToolsText.set(val)}
                  />
                </Field>

                <View style={{ flexDirection: "row", gap: 12 }}>
                  <View style={{ flex: 1 }}>
                    <Field label={L("Timeout (ms)", "超时时间 (ms)")}>
                      <Input
                        value={timeoutMs()}
                        placeholder="15000"
                        onChange={(val) => timeoutMs.set(val)}
                      />
                    </Field>
                  </View>
                  <View style={{ flex: 1 }}>
                    <Field label={L("Max Output Chars", "最大输出字符数")}>
                      <Input
                        value={maxOutputChars()}
                        placeholder="32000"
                        onChange={(val) => maxOutputChars.set(val)}
                      />
                    </Field>
                  </View>
                </View>
              </View>
            }
          >
            <View style={{ gap: 12, paddingRight: 4 }}>
              <Field label={L("Server Name", "服务名称")} required>
                <Input
                  testID="mcp-name-input"
                  value={name()}
                  placeholder="crm"
                  onChange={(val) => name.set(val)}
                />
              </Field>

              <If
                when={transport() === "stdio"}
                else={
                  <View style={{ gap: 12 }}>
                    <Field label={L("MCP Endpoint URL", "服务 URL")} required>
                      <Input
                        value={url()}
                        placeholder="http://127.0.0.1:18977/mcp"
                        onChange={(val) => url.set(val)}
                      />
                    </Field>
                    <Field label={L("Headers (Header: Value per line)", "请求头（每行 Header: Value）")}>
                      <Textarea
                        value={headersText()}
                        monospace
                        minHeight={84}
                        placeholder="Authorization: Bearer ${MCP_TOKEN}"
                        onChange={(val) => headersText.set(val)}
                      />
                    </Field>
                  </View>
                }
              >
                <View style={{ gap: 12 }}>
                  <Field label={L("Quick Parse Command", "快速解析启动命令")}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Input
                        value={quickCommand()}
                        placeholder="npx -y @modelcontextprotocol/server-filesystem ."
                        onChange={(val) => quickCommand.set(val)}
                        onSubmit={handleParseQuickCommand}
                        style={{ flex: 1 }}
                      />
                      <Button
                        size="sm"
                        variant="secondary"
                        label={L("Parse", "解析填充")}
                        onPress={handleParseQuickCommand}
                      />
                    </View>
                  </Field>
                  <Field label={L("Command", "启动命令")} required>
                    <Input
                      testID="mcp-command-input"
                      value={command()}
                      placeholder="npx"
                      onChange={(val) => command.set(val)}
                    />
                  </Field>
                  <Field label={L("Arguments (one per line)", "命令参数（每行一个）")}>
                    <Textarea
                      value={argsText()}
                      monospace
                      minHeight={92}
                      placeholder={"-y\n@modelcontextprotocol/server-filesystem\n."}
                      onChange={(val) => argsText.set(val)}
                    />
                  </Field>
                </View>
              </If>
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
            label={L("Save MCP", "保存服务")}
            loading={saving()}
            testID="mcp-save-btn"
            onPress={() => void handleSave()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
