import { Scroll, Text, View } from "nsh";
import { L } from "../lib/i18n";
import { formatBytes } from "../lib/statusFormat";
import { useWorkbenchStore } from "../store/workbenchStore";
import {
  alpha,
  Button,
  colors,
  corner,
  edge,
  fill,
  font,
  IconButton,
  leading,
  MarkdownView,
  mono,
  Popover,
  size,
  space,
  Spinner,
  Tooltip,
  touch,
  tracking,
} from "../ui";

/**
 * Non-intrusive titlebar update indicator and anchored release-notes Popover
 * (`DESIGN.md §5.8`, modeled after CyberAPI's R2 update experience).
 */
export function TitlebarUpdateChip() {
  const store = useWorkbenchStore();
  const updater = store.updater;

  const info = () => updater.available();

  const chipLabel = () => {
    const cur = info();
    if (!cur) return "";
    return updater.error() ? `v${cur.version} · ${L("Retry", "重试")}` : `v${cur.version}`;
  };

  const chipAccessibilityLabel = () => {
    const cur = info();
    if (!cur) return L("Software update", "软件更新");
    return updater.error()
      ? L(`Update to v${cur.version} failed — open to retry`, `更新至 v${cur.version} 失败 — 点击重试`)
      : L(`Marklet v${cur.version} available — view release notes`, `发现新版本 Marklet v${cur.version} — 查看更新说明`);
  };

  const downloadLabel = () => {
    const pct = updater.downloadPercent();
    if (pct !== null) return `${pct}%`;
    const p = updater.progress();
    if (p && p.received > 0) return formatBytes(p.received);
    return L("Downloading…", "下载中…");
  };

  const downloadTooltip = () => {
    const ver = info()?.version ?? "";
    const p = updater.progress();
    if (p && p.total && p.total > 0) {
      return L(
        `Downloading v${ver} (${formatBytes(p.received)} / ${formatBytes(p.total)})`,
        `正在下载 v${ver}（${formatBytes(p.received)} / ${formatBytes(p.total)}）`,
      );
    }
    if (p && p.received > 0) {
      return L(
        `Downloading v${ver} (${formatBytes(p.received)})`,
        `正在下载 v${ver}（${formatBytes(p.received)}）`,
      );
    }
    return L(`Downloading v${ver}…`, `正在下载 v${ver}…`);
  };

  const installActionLabel = () => {
    const cur = info();
    if (updater.error()) return L("Retry Update", "重试更新");
    if (cur?.canInstall) return L("Update & Restart", "更新并重启");
    return L("Download Update", "前往下载");
  };

  return (
    <If when={updater.isChipVisible()}>
      <View
        testID="titlebar-update-container"
        style={{ flexDirection: "row", alignItems: "center", gap: 4, flexShrink: 0 }}
      >
        <If when={updater.phase() === "checking"}>
          <Button
            testID="titlebar-update-checking"
            size="sm"
            variant="ghost"
            loading
            disabled
            label={L("Checking…", "检查更新…")}
            tooltip={L("Checking for Marklet updates…", "正在检查 Marklet 更新…")}
          />
        </If>

        <If when={updater.phase() === "downloading"}>
          <View
            testID="titlebar-update-downloading"
            tooltip={!touch ? <Tooltip label={downloadTooltip()} /> : undefined}
            style={{
              minHeight: size.controlSm,
              flexDirection: "row",
              alignItems: "center",
              gap: space.sm,
              paddingLeft: space.md,
              paddingRight: 2,
              borderRadius: corner.control,
              borderCurve: "continuous",
              borderWidth: 1,
              borderColor: alpha(colors.text, edge.rest),
              backgroundColor: alpha(colors.text, fill.rest),
            }}
          >
            <Spinner size={12} tint={colors.info} />
            <Text
              testID="titlebar-update-downloading-label"
              style={{
                fontSize: font.xs,
                lineHeight: leading.xs,
                letterSpacing: tracking.caption,
                fontWeight: "500",
                color: colors.text,
                fontVariant: ["tabular-nums"],
              }}
            >
              {downloadLabel()}
            </Text>
            <IconButton
              testID="titlebar-update-cancel"
              icon="close"
              size="sm"
              label={L("Cancel download", "取消下载")}
              onPress={() => updater.cancelDownload()}
            />
          </View>
        </If>

        <If when={updater.phase() === "installing"}>
          <Button
            testID="titlebar-update-installing"
            size="sm"
            variant="secondary"
            loading
            disabled
            label={L("Installing…", "正在安装…")}
          />
        </If>

        <If when={updater.phase() === "ready"}>
          <Button
            testID="titlebar-update-restart"
            size="sm"
            variant="primary"
            icon="refresh"
            label={L("Restart to Update", "重启完成更新")}
            tooltip={L("Update staged — click to restart Marklet", "更新已就绪 — 点击重启 Marklet 完成安装")}
            onPress={() => void updater.restartToApplyUpdate()}
          />
        </If>

        <If when={updater.phase() === "idle" && Boolean(info()) && !updater.dismissedForSession()}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 2 }}>
            <Popover
              testID="titlebar-update-popover"
              contentTestID="titlebar-update-popover-content"
              open={updater.popoverOpen()}
              onOpenChange={(open) => updater.setPopoverOpen(open)}
              placement="bottom"
              align="end"
              minWidth={340}
              maxWidth={400}
              padding={space.lg}
              accessibilityLabel={L("Software update details", "软件更新详情")}
              trigger={
                <Button
                  testID={updater.error() ? "titlebar-update-retry-chip" : "titlebar-update-chip"}
                  size="sm"
                  variant={updater.error() ? "danger" : "outline"}
                  tone={updater.error() ? undefined : "accent"}
                  icon={updater.error() ? "alert" : "download"}
                  hasPopup
                  expanded={updater.popoverOpen()}
                  label={chipLabel()}
                  accessibilityLabel={chipAccessibilityLabel()}
                />
              }
            >
              <View style={{ width: 356, maxWidth: "100%", gap: 12 }}>
                <View style={{ flexDirection: "row", alignItems: "baseline", justifyContent: "space-between", gap: 8 }}>
                  <Text
                    style={{
                      fontSize: font.sm,
                      lineHeight: leading.sm,
                      letterSpacing: tracking.section,
                      fontWeight: "600",
                      color: colors.text,
                    }}
                  >
                    {L(`Marklet v${info()?.version ?? ""} available`, `发现新版本 v${info()?.version ?? ""}`)}
                  </Text>
                  <Text
                    style={{
                      fontFamily: mono,
                      fontSize: font.xs,
                      lineHeight: leading.xs,
                      color: colors.muted,
                      fontVariant: ["tabular-nums"],
                    }}
                  >
                    {`${updater.currentVersion()} → ${info()?.version ?? ""}`}
                  </Text>
                </View>

                <If when={Boolean(info()?.notes)}>
                  <View
                    style={{
                      borderRadius: corner.field,
                      borderCurve: "continuous",
                      borderWidth: 1,
                      borderColor: colors.line,
                      backgroundColor: colors.inset,
                      overflow: "hidden",
                    }}
                  >
                    <Scroll style={{ maxHeight: 220 }} contentStyle={{ padding: 10 }}>
                      <MarkdownView markdown={info()?.notes ?? ""} />
                    </Scroll>
                  </View>
                </If>

                <If when={Boolean(info() && !info()!.canInstall)}>
                  <Text style={{ fontSize: font.xs, lineHeight: leading.xs, color: colors.muted }}>
                    {L(
                      "In-place installation is unavailable for this installation location. Download the release package manually.",
                      "当前安装位置不支持自动覆盖更新，请前往发布页手动下载安装包。",
                    )}
                  </Text>
                </If>

                <If when={Boolean(updater.error())}>
                  <Text
                    testID="popover-update-error"
                    style={{ fontSize: font.xs, lineHeight: leading.xs, color: colors.danger }}
                  >
                    {L(`Update failed: ${updater.error() ?? ""}`, `更新失败：${updater.error() ?? ""}`)}
                  </Text>
                </If>

                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Button
                    testID="popover-update-skip"
                    size="sm"
                    variant="ghost"
                    label={L("Skip This Version", "跳过此版本")}
                    onPress={() => updater.skipVersion()}
                  />
                  <View style={{ flex: 1 }} />
                  <IconButton
                    testID="popover-update-release-page"
                    size="sm"
                    icon="popout"
                    label={L("Open GitHub Release page", "打开 GitHub 发布页")}
                    onPress={() => {
                      const pageUrl = info()?.releasePageUrl;
                      if (pageUrl) store.host.openExternalUrl(pageUrl);
                    }}
                  />
                  <Button
                    testID="popover-update-install"
                    size="sm"
                    variant="primary"
                    icon={info()?.canInstall ? "download" : "popout"}
                    label={installActionLabel()}
                    onPress={() => void updater.downloadAndInstall()}
                  />
                </View>
              </View>
            </Popover>

            <If when={!updater.error()}>
              <IconButton
                testID="titlebar-update-dismiss"
                icon="close"
                size="sm"
                label={L("Dismiss update badge for this session", "本次会话隐藏更新提示")}
                onPress={() => updater.dismiss()}
              />
            </If>
          </View>
        </If>
      </View>
    </If>
  );
}
