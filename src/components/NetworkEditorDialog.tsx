import { effect, Scroll, signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { useWorkbenchStore } from "../store/workbenchStore";
import type {
  NetworkProfileEntry,
  NetworkProfileOverviewItem,
  NetworkProfileTestResult,
} from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  Indicator,
  Input,
  ModalDialog,
  mono,
  Switch,
  Textarea,
} from "../ui";

function parseLineList(raw: string): string[] {
  return Array.from(
    new Set(
      raw
        .split(/[\n,]/)
        .map((s) => s.trim())
        .filter(Boolean),
    ),
  );
}

export function formatNetworkReasonLabel(reason: string): string {
  switch (reason) {
    case "cidr_matched":
      return L("Matched local CIDR", "命中本机 CIDR 网段");
    case "probe_matched":
      return L("Intranet probe reachable", "内网探测可达");
    case "cidr_and_probe_matched":
      return L("Matched CIDR & intranet probe", "本机网段与内网探测均命中");
    case "cidr_mismatch":
      return L("Local IP outside configured CIDRs", "本机网卡 IP 未命中配置网段");
    case "probe_failed":
      return L("All intranet probes failed", "内网探测目标均不可达");
    case "empty_profile":
      return L("No CIDRs or probes configured", "未配置任何网段或探测地址");
    default:
      return reason;
  }
}

export function NetworkEditorDialog(props: {
  open: boolean;
  initial: NetworkProfileOverviewItem | null;
  onOpenChange: (open: boolean) => void;
}) {
  const store = useWorkbenchStore();
  const name = signal("");
  const label = signal("");
  const cidrsText = signal("");
  const probesText = signal("");
  const excludeVpn = signal(false);
  const errorMsg = signal<string | null>(null);
  const saving = signal(false);
  const testing = signal(false);
  const testResult = signal<NetworkProfileTestResult | null>(null);

  effect(() => {
    if (!props.open) return;
    const init = props.initial;
    errorMsg.set(null);
    testResult.set(null);
    if (init) {
      name.set(init.name);
      label.set(init.label ?? "");
      cidrsText.set(init.cidrs.join("\n"));
      probesText.set(init.probes.join("\n"));
      excludeVpn.set(Boolean(init.exclude_vpn));
    } else {
      name.set("");
      label.set("");
      cidrsText.set("");
      probesText.set("");
      excludeVpn.set(false);
    }
  });

  const buildEntry = (): NetworkProfileEntry => ({
    label: label().trim() || null,
    cidrs: parseLineList(cidrsText()),
    probes: parseLineList(probesText()),
    exclude_vpn: excludeVpn(),
  });

  const handleTestDraft = async () => {
    errorMsg.set(null);
    testing.set(true);
    try {
      const res = await store.catalog.testNetworkProfile({
        name: name().trim() || undefined,
        profile: buildEntry(),
      });
      testResult.set(res);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      testing.set(false);
    }
  };

  const handleSave = async () => {
    const trimmedName = name().trim();
    if (!trimmedName) {
      errorMsg.set(L("Network ID is required.", "请填写网络档案标识（如 office）。"));
      return;
    }
    errorMsg.set(null);
    saving.set(true);
    try {
      const entry = buildEntry();
      await store.catalog.upsertNetworkProfile({
        previousName: props.initial?.name ?? null,
        name: trimmedName,
        label: entry.label,
        cidrs: entry.cidrs,
        probes: entry.probes,
        exclude_vpn: entry.exclude_vpn,
      });
      props.onOpenChange(false);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      saving.set(false);
    }
  };

  return (
    <ModalDialog
      testID="network-editor-dialog"
      open={props.open}
      title={
        props.initial
          ? L(`Edit network "${props.initial.name}"`, `编辑网络档案“${props.initial.name}”`)
          : L("Add network profile", "添加全局网络档案")
      }
      description={L(
        "Stored only in your local ~/.marklet/config/networks.yaml and available to scheduled workflows in every workspace.",
        "仅保存在本机 ~/.marklet/config/networks.yaml，所有工作区的定时任务均可按名称引用，不会提交进 Git。",
      )}
      onOpenChange={props.onOpenChange}
    >
      <View style={{ gap: 14, maxHeight: 560 }}>
        <Scroll style={{ maxHeight: 450 }}>
          <View style={{ gap: 12 }}>
            <View style={{ flexDirection: "row", gap: 10 }}>
              <View style={{ flex: 1 }}>
                <Field
                  label={L("Network ID", "网络标识（ID）")}
                  description={L("Lowercase letters, digits, - or _", "小写字母、数字、- 或 _（如 office）")}
                  required
                >
                  <Input
                    testID="network-editor-name"
                    value={name()}
                    placeholder="office"
                    onChange={(val) => name.set(val)}
                  />
                </Field>
              </View>
              <View style={{ flex: 1 }}>
                <Field
                  label={L("Display name (optional)", "显示名称（可选）")}
                  description={L("Shown in selectors & status", "显示在下拉选择和状态标签中")}
                >
                  <Input
                    testID="network-editor-label"
                    value={label()}
                    placeholder={L("Office LAN", "公司办公网")}
                    onChange={(val) => label.set(val)}
                  />
                </Field>
              </View>
            </View>

            <Field
              label={L("Local IP CIDRs (one per line)", "本机网卡 CIDR 网段（每行一个，任一命中）")}
              description={L(
                "Matched locally in memory first; if both CIDRs and probes are set, probes only run when a CIDR matches.",
                "优先在内存比对本机网卡 IP；同时配置探测地址时，仅网段命中后才发起探测，外网环境零发包。",
              )}
            >
              <Textarea
                testID="network-editor-cidrs"
                monospace
                minHeight={68}
                value={cidrsText()}
                placeholder={"10.20.0.0/16\n172.16.10.0/24"}
                onChange={(val) => cidrsText.set(val)}
              />
            </Field>

            <Field
              label={L("Intranet probes (tcp:// or http(s)://, one per line)", "内网探测地址（每行一个，任一可达）")}
              description={L(
                "Direct connection bypassing system proxies. HTTPS verifies server certificates; HTTP 1xx-4xx counts as reachable.",
                "直连绕过系统代理；HTTPS 强制校验服务端证书，收到 HTTP 1xx-4xx（含 401/403/302）均视为内网可达。",
              )}
            >
              <Textarea
                testID="network-editor-probes"
                monospace
                minHeight={68}
                value={probesText()}
                placeholder={"https://git.internal.example.com\ntcp://10.20.1.10:443"}
                onChange={(val) => probesText.set(val)}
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
                  {L("Exclude VPN tunnels", "排除 VPN 隧道流量")}
                </Text>
                <Text style={{ fontSize: 12, color: colors.muted }}>
                  {L(
                    "Off by default (matches over corporate VPN). Turn on to restrict strictly to physical LAN.",
                    "默认关闭（连上公司 VPN 即可执行）；开启后仅限在物理局域网执行，排除 utun/tun 等虚拟网卡。",
                  )}
                </Text>
              </View>
              <Switch
                testID="network-editor-exclude-vpn"
                label={L("Exclude VPN tunnels", "排除 VPN 隧道")}
                checked={excludeVpn()}
                onChange={(v) => excludeVpn.set(v)}
              />
            </View>

            <If when={Boolean(testResult())}>
              <View
                testID="network-editor-test-result"
                style={{
                  borderRadius: corner.item,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: colors.inset,
                  padding: 10,
                  gap: 6,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <Indicator status={testResult()!.matched ? "done" : "idle"} />
                  <Badge
                    size="sm"
                    variant={testResult()!.matched ? "info" : "warn"}
                    label={testResult()!.matched ? L("Matched", "已命中") : L("Not matched", "未命中")}
                  />
                  <Text style={{ fontSize: 12.5, color: colors.text }}>
                    {formatNetworkReasonLabel(testResult()!.reason)}
                  </Text>
                  <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.faint }}>
                    {`${testResult()!.duration_ms}ms`}
                  </Text>
                </View>
                <If when={Boolean(testResult()!.matched_ip)}>
                  <Text style={{ fontFamily: mono, fontSize: 12, color: colors.muted }}>
                    {L(
                      `Matched ${testResult()!.matched_interface ?? ""} (${testResult()!.matched_ip}) via ${testResult()!.matched_cidr ?? ""}`,
                      `命中网卡 ${testResult()!.matched_interface ?? ""} (${testResult()!.matched_ip}) · ${testResult()!.matched_cidr ?? ""}`,
                    )}
                  </Text>
                </If>
                <Each of={testResult()!.probe_results} key={(p) => p.target}>
                  {(probe) => (
                    <Text
                      style={{
                        fontFamily: mono,
                        fontSize: 11.5,
                        color: probe().ok ? colors.muted : colors.danger,
                      }}
                    >
                      {`${probe().ok ? "OK" : "FAIL"} · ${probe().target} · ${probe().detail} (${probe().latency_ms}ms)`}
                    </Text>
                  )}
                </Each>
              </View>
            </If>
          </View>
        </Scroll>

        <If when={Boolean(errorMsg())}>
          <Text testID="network-editor-error" style={{ fontSize: 12.5, color: colors.danger }}>
            {errorMsg()!}
          </Text>
        </If>

        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <Button
            size="sm"
            variant="outline"
            icon="play"
            label={L("Test now", "立即检测")}
            loading={testing()}
            testID="network-editor-test-btn"
            onPress={() => void handleTestDraft()}
          />
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => props.onOpenChange(false)}
            />
            <Button
              variant="primary"
              icon="save"
              label={L("Save network", "保存网络")}
              loading={saving()}
              testID="network-editor-save-btn"
              onPress={() => void handleSave()}
            />
          </View>
        </View>
      </View>
    </ModalDialog>
  );
}
