import { computed, linkedSignal, Text, View } from "nsh";
import { parseAllowedHostsText } from "../../components/tool-editor/ToolTsFields";
import { L } from "../../lib/i18n";
import { Badge, Button, colors, SettingsGroup, SettingsItem, Textarea } from "../../ui";

export function SandboxNetworkCard(props: {
  allowedHosts: string[];
  saving: boolean;
  onSave: (hosts: string[]) => void;
  testID?: string;
}) {
  const savedHostsText = computed(() => props.allowedHosts.join("\n"));
  const draft = linkedSignal(() => savedHostsText());

  const parsedDraft = () => parseAllowedHostsText(draft());
  const isDirty = () => parsedDraft().join("\n") !== props.allowedHosts.join("\n");

  return (
    <SettingsGroup
      testID={props.testID}
      title={L("Sandbox HTTP Allowlist", "TS 沙箱 HTTP 域名白名单")}
      hint={L(
        "Outbound HTTP/HTTPS hosts permitted for TypeScript sandbox tools (fetch / ctx.fetch). Empty denies all network access.",
        "允许 TypeScript 沙箱工具（fetch / ctx.fetch）访问的 HTTP/HTTPS 域名白名单；留空默认禁止所有外网请求。",
      )}
    >
      <SettingsItem first>
        <View style={{ gap: 10 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            <If
              when={props.allowedHosts.length > 0}
              else={
                <Badge
                  size="sm"
                  variant="neutral"
                  label={L("Deny all (default)", "默认全禁")}
                />
              }
            >
              <>
                <Badge
                  size="sm"
                  variant="accent"
                  label={L(
                    `${props.allowedHosts.length} allowed`,
                    `已放行 ${props.allowedHosts.length} 条`,
                  )}
                />
                <Each of={props.allowedHosts} key={(h) => h}>
                  {(host) => <Badge size="sm" variant="neutral" label={host()} />}
                </Each>
              </>
            </If>
          </View>

          <Textarea
            testID="sandbox-allowed-hosts-input"
            value={draft()}
            monospace
            minHeight={72}
            placeholder={"api.github.com\n*.weixin.qq.com\n127.0.0.1:8080"}
            onChange={(val) => draft.set(val)}
          />

          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
            <Text style={{ fontSize: 12, color: colors.faint }}>
              {L(
                "One domain or wildcard per line (e.g. api.github.com, *.weixin.qq.com, 127.0.0.1:8080).",
                "每行一条域名或通配符（如 api.github.com、*.weixin.qq.com、127.0.0.1:8080）。",
              )}
            </Text>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <If when={parsedDraft().length > 0 || props.allowedHosts.length > 0}>
                <Button
                  size="sm"
                  variant="ghost"
                  label={L("Clear", "清空")}
                  testID="clear-sandbox-hosts-btn"
                  disabled={props.saving}
                  onPress={() => {
                    draft.set("");
                    props.onSave([]);
                  }}
                />
              </If>
              <Button
                size="sm"
                variant="primary"
                icon="save"
                label={L("Save Allowlist", "保存白名单")}
                testID="save-sandbox-hosts-btn"
                loading={props.saving}
                disabled={!isDirty() || props.saving}
                onPress={() => props.onSave(parsedDraft())}
              />
            </View>
          </View>
        </View>
      </SettingsItem>
    </SettingsGroup>
  );
}
