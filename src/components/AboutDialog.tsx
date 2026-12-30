import { arch } from "os";
import { Image, platform, Text, View } from "nsh";
import appIcon from "../../assets/icon.png";
import { GITHUB_REPO_URL } from "../lib/appVersion";
import { L } from "../lib/i18n";
import { useWorkbenchStore } from "../store/workbenchStore";
import {
  Button,
  cardEdge,
  colors,
  corner,
  font,
  leading,
  ModalDialog,
  mono,
  tracking,
} from "../ui";

function safeHostArch(): string {
  try {
    return arch();
  } catch {
    return "unknown";
  }
}

function MetadataRow(props: { label: string; value: string; monoValue?: boolean }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 12,
        paddingVertical: 3,
      }}
    >
      <Text style={{ fontSize: font.xs, lineHeight: leading.xs, color: colors.muted }}>
        {props.label}
      </Text>
      <Text
        style={{
          flexShrink: 1,
          fontSize: font.xs,
          lineHeight: leading.xs,
          fontWeight: "500",
          fontFamily: props.monoValue ? mono : undefined,
          fontVariant: ["tabular-nums"],
          color: colors.text,
          numberOfLines: 1,
        }}
      >
        {props.value}
      </Text>
    </View>
  );
}

/** Standalone About dialog showing app metadata, runtime environment, and live update trigger. */
export function AboutDialog() {
  const store = useWorkbenchStore();
  const updater = store.updater;
  const hostArch = safeHostArch();

  const versionDisplay = () => {
    const build = updater.shell().build;
    const base = `v${updater.currentVersion()}`;
    return build != null ? `${base} (build ${build})` : base;
  };

  const engineModeDisplay = () =>
    store.daemonMode() === "external"
      ? L("External daemon", "独立守护进程")
      : L("In-process", "进程内置");

  return (
    <ModalDialog
      open={store.shell.isAboutModalOpen()}
      testID="about-marklet-dialog"
      width={440}
      title={L("About Marklet", "关于 Marklet")}
      onOpenChange={(open) => store.shell.setAboutModalOpen(open)}
    >
      <View style={{ gap: 14 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
          <Image
            src={appIcon}
            style={{
              width: 52,
              height: 52,
              borderRadius: 12,
              borderCurve: "continuous",
            }}
          />
          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
            <Text
              style={{
                fontSize: font.md,
                lineHeight: leading.md,
                letterSpacing: tracking.title,
                fontWeight: "600",
                color: colors.text,
              }}
            >
              Marklet
            </Text>
            <Text
              style={{
                fontSize: font.xs,
                lineHeight: leading.xs,
                color: colors.muted,
              }}
            >
              {L(
                "Local-first composable Markdown workflow workbench",
                "本地优先的可组合 Markdown 工作流工作台",
              )}
            </Text>
          </View>
        </View>

        <View
          style={{
            backgroundColor: colors.surface,
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            paddingHorizontal: 14,
            paddingVertical: 10,
            gap: 4,
          }}
        >
          <MetadataRow label={L("Version", "版本")} value={versionDisplay()} monoValue />
          <MetadataRow
            label={L("NSH Runtime", "NSH 运行时")}
            value={`v${updater.shell().nshVersion}`}
            monoValue
          />
          <MetadataRow
            label={L("Platform", "运行平台")}
            value={`${platform.os} / ${hostArch}`}
            monoValue
          />
          <MetadataRow label={L("Engine Mode", "引擎模式")} value={engineModeDisplay()} />
          <MetadataRow label={L("License", "开源协议")} value="Apache-2.0" />
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Button
            testID="about-github-btn"
            size="sm"
            variant="ghost"
            icon="popout"
            label="GitHub"
            onPress={() => store.host.openExternalUrl(GITHUB_REPO_URL)}
          />
          <View style={{ flex: 1 }} />
          <If
            when={updater.phase() === "ready"}
            else={
              <If
                when={Boolean(updater.available())}
                else={
                  <Button
                    testID="about-check-updates-btn"
                    size="sm"
                    variant="outline"
                    loading={updater.phase() === "checking"}
                    disabled={updater.phase() !== "idle"}
                    label={
                      updater.phase() === "checking"
                        ? L("Checking…", "正在检查…")
                        : L("Check for Updates", "检查更新")
                    }
                    onPress={() => void updater.checkManual()}
                  />
                }
              >
                <Button
                  testID="about-update-action-btn"
                  size="sm"
                  variant="primary"
                  icon="download"
                  label={L(
                    `Update to v${updater.available()?.version ?? ""}`,
                    `更新至 v${updater.available()?.version ?? ""}`,
                  )}
                  onPress={() => {
                    store.shell.setAboutModalOpen(false);
                    updater.setPopoverOpen(true);
                  }}
                />
              </If>
            }
          >
            <Button
              testID="about-update-action-btn"
              size="sm"
              variant="primary"
              icon="refresh"
              label={L("Restart to Update", "重启完成更新")}
              onPress={() => void updater.restartToApplyUpdate()}
            />
          </If>
          <Button
            testID="about-close-btn"
            size="sm"
            variant="ghost"
            label={L("Close", "关闭")}
            onPress={() => store.shell.setAboutModalOpen(false)}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
