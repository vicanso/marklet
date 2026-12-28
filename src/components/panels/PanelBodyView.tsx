import { Scroll, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { PanelDiagnostic, PanelStateSnapshot } from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  CodeEditor,
  Collapsible,
  colors,
  confirmDestructiveAction,
  corner,
  DisclosureButton,
  Icon,
  mono,
  Separator,
  Sheet,
  Spinner,
  tints,
} from "../../ui";
import { PanelNodeRenderer } from "./PanelNodeRenderer";

export interface PanelBodyViewProps {
  panelName: string;
  snapshot: PanelStateSnapshot | null;
  errorText: string | null;
  loading: boolean;
  sourceOpen: boolean;
  sourceDraft: string;
  sourceDiagnostics: readonly PanelDiagnostic[];
  sourceSaving: boolean;
  testIdPrefix?: string;
  scrollTestID?: string;
  onDraftChange: (next: string) => void;
  onOpenSource: () => void;
  onCloseSource: () => void;
  onSaveSource: () => void;
  onDelete: () => void;
  onReload: () => void;
  onInvoke: (handlerId: string, val?: unknown) => Promise<void> | void;
  onViewportChange?: (width: number, height: number) => void;
}

/** Shared body for docked and detached Workspace Panels (source drawer, error view, live tree, console). */
export function PanelBodyView(props: PanelBodyViewProps) {
  const store = useWorkbenchStore();
  const logsOpen = signal(false);
  const tid = (suffix: string) => `${props.testIdPrefix ?? "panel"}-${suffix}`;

  const handleConfirmDelete = async () => {
    const confirmed = await confirmDestructiveAction({
      title: L(
        `Delete panel "panels/${props.panelName}.tsx"?`,
        `删除面板“panels/${props.panelName}.tsx”？`,
      ),
      description: L(
        `Permanently deletes panels/${props.panelName}.tsx from disk. This action cannot be undone.`,
        `将从工作区磁盘永久删除 panels/${props.panelName}.tsx 源文件，此操作无法撤销。`,
      ),
      confirmLabel: L("Delete", "删除"),
    });
    if (!confirmed) return;
    props.onDelete();
  };

  return (
    <View
      style={{ flex: 1, minHeight: 0 }}
      onLayout={(e) => {
        const w = Math.round(e.bounds.size.width);
        const h = Math.round(e.bounds.size.height);
        if (w > 0 && h > 0) {
          props.onViewportChange?.(w, h);
        }
      }}
    >
      {/* Edge-docked native sheet source editor */}
      <Sheet
        open={props.sourceOpen}
        onOpenChange={(open) => {
          if (!open) props.onCloseSource();
        }}
        side="right"
        width={540}
        testID={tid("source-drawer")}
        title={`panels/${props.panelName}.tsx`}
        accessibilityLabel={L("Panel source editor", "面板源码编辑器")}
        footer={
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <Button
              testID={tid("delete-btn")}
              size="sm"
              variant="danger"
              label={L("Delete", "删除")}
              onPress={() => void handleConfirmDelete()}
            />
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Button
                testID={tid("close-source-btn")}
                size="sm"
                variant="ghost"
                label={L("Close", "关闭")}
                onPress={props.onCloseSource}
              />
              <Button
                testID={tid("save-source-btn")}
                size="sm"
                variant="primary"
                loading={props.sourceSaving}
                label={L("Save & Reload", "保存并重载")}
                onPress={props.onSaveSource}
              />
            </View>
          </View>
        }
      >
        <View
          style={{
            flex: 1,
            minHeight: 0,
            borderWidth: 1,
            borderColor: colors.border,
            borderRadius: corner.field,
            overflow: "hidden",
          }}
        >
          <CodeEditor
            flex
            testID={tid("source-editor")}
            value={props.sourceDraft}
            language="typescript"
            minHeight={260}
            typeDefinitions={store.panels.markletEnvDts()}
            onChange={props.onDraftChange}
          />
        </View>
        <If when={props.sourceDiagnostics.length > 0}>
          <View style={{ gap: 4 }}>
            <Each of={props.sourceDiagnostics} key={(d, i) => `${d.code}:${i}`}>
              {(d) => (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Badge
                    size="sm"
                    variant={d().severity === "error" ? "danger" : "warn"}
                    label={d().code}
                  />
                  <Text style={{ flex: 1, fontSize: 11.5, color: colors.muted }}>
                    {d().message}
                  </Text>
                </View>
              )}
            </Each>
          </View>
        </If>
      </Sheet>

      {/* Runtime or validation error card */}
      <If
        when={!props.errorText}
        else={
          <Scroll style={{ flex: 1, minHeight: 0 }} contentStyle={{ padding: 14, gap: 12 }}>
            <View
              testID={tid("error-card")}
              style={{
                padding: 12,
                gap: 8,
                borderRadius: corner.field,
                borderWidth: 1,
                borderColor: alpha(colors.danger, 0.35),
                backgroundColor: tints.danger,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Icon name="alert" size={15} tint={colors.danger} />
                <Text style={{ fontSize: 13, fontWeight: "600", color: colors.danger }}>
                  {L("Panel Error", "面板运行或校验错误")}
                </Text>
              </View>
              <View selectable>
                <Text style={{ fontSize: 12, fontFamily: mono, color: colors.text }}>
                  {props.errorText ?? ""}
                </Text>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingTop: 4 }}>
                <Button
                  testID={tid("error-edit-btn")}
                  size="sm"
                  variant="secondary"
                  label={L("Edit Source", "编辑源码")}
                  onPress={props.onOpenSource}
                />
                <Button
                  testID={tid("error-reload-btn")}
                  size="sm"
                  variant="primary"
                  icon="refresh"
                  label={L("Reload", "重试加载")}
                  onPress={props.onReload}
                />
              </View>
            </View>
          </Scroll>
        }
      >
        {/* Live mounted panel tree */}
        <If
          when={!props.loading || Boolean(props.snapshot?.root)}
          else={
            <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 8 }}>
              <Spinner size={18} tint={colors.muted} />
              <Text style={{ fontSize: 12.5, color: colors.muted }}>
                {L("Loading panel…", "正在加载面板…")}
              </Text>
            </View>
          }
        >
          <Scroll
            testID={props.scrollTestID ?? "workspace-panel-scroll"}
            style={{ flex: 1, minHeight: 0 }}
            contentStyle={{ padding: 14, gap: 12 }}
          >
            <PanelNodeRenderer
              root={() => props.snapshot?.root ?? null}
              onInvoke={props.onInvoke}
            />
          </Scroll>
        </If>
      </If>

      {/* Optional panel console log strip */}
      <If when={(props.snapshot?.logs?.length ?? 0) > 0}>
        <View
          style={{
            borderTopWidth: 0.5,
            borderTopColor: colors.line,
            backgroundColor: colors.background,
            paddingHorizontal: 10,
            paddingVertical: 6,
            gap: 6,
          }}
        >
          <DisclosureButton
            expanded={logsOpen()}
            testID={tid("console-toggle")}
            accessibilityLabel={L("Toggle panel console", "展开或收起面板日志")}
            onPress={() => logsOpen.update((v) => !v)}
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              borderRadius: corner.icon,
            }}
          >
            <>
              <Text style={{ fontSize: 11.5, fontWeight: "500", color: colors.muted }}>
                {L(
                  `Panel Console (${props.snapshot?.logs.length ?? 0})`,
                  `面板日志 (${props.snapshot?.logs.length ?? 0})`,
                )}
              </Text>
              <Icon
                name={logsOpen() ? "chevron-down" : "chevron"}
                size={12}
                tint={colors.faint}
              />
            </>
          </DisclosureButton>
          <Collapsible
            open={logsOpen()}
            content={
              <View style={{ gap: 6 }}>
                <Separator />
                <Scroll style={{ maxHeight: 110 }} contentStyle={{ gap: 2 }}>
                  <Each of={props.snapshot?.logs ?? []} key={(l, i) => `${i}:${l}`}>
                    {(line) => (
                      <View selectable>
                        <Text style={{ fontSize: 11, fontFamily: mono, color: colors.muted }}>
                          {line()}
                        </Text>
                      </View>
                    )}
                  </Each>
                </Scroll>
              </View>
            }
          />
        </View>
      </If>
    </View>
  );
}
