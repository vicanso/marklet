import { effect, signal, Text, View } from "nsh";
import { pickWorkspaceDirectory } from "../lib/desktopFiles";
import { L } from "../lib/i18n";
import { useWorkbenchStore } from "../store/workbenchStore";
import {
  Button,
  colors,
  corner,
  Field,
  Input,
  ModalDialog,
  mono,
  Segmented,
  tracking,
} from "../ui";

function previewWorkspaceSlug(rawName: string): string {
  const clean = rawName
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return clean || "workspace";
}

export function NewWorkspaceDialog() {
  const store = useWorkbenchStore();
  const name = signal("");
  const template = signal<"blank" | "starter">("blank");
  const customPathOpen = signal(false);
  const customPath = signal("");
  const creating = signal(false);
  const errorMsg = signal<string | null>(null);

  let wasOpen = false;
  effect(() => {
    const open = store.shell.isNewWorkspaceModalOpen();
    if (open && !wasOpen) {
      wasOpen = true;
      name.set("");
      template.set("blank");
      customPathOpen.set(false);
      customPath.set("");
      errorMsg.set(null);
      if (!store.workspaces.defaultWorkspacesDir()) {
        void store.workspaces.refreshList().catch(() => {});
      }
    } else if (!open) {
      wasOpen = false;
    }
  });

  const defaultRoot = () => store.workspaces.defaultWorkspacesDir().trim() || "~/.marklet/workspaces";
  const resolvedPreviewPath = () => {
    const custom = customPath().trim();
    if (custom) return custom;
    const base = defaultRoot().replace(/[\\/]+$/, "");
    return `${base}/${previewWorkspaceSlug(name())}`;
  };

  const handleChooseDir = async () => {
    try {
      const picked = await pickWorkspaceDirectory();
      if (picked) {
        customPath.set(picked);
        errorMsg.set(null);
      }
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    }
  };

  const handleClose = () => {
    if (creating()) return;
    store.shell.setNewWorkspaceModalOpen(false);
  };

  const handleSubmit = async () => {
    if (creating()) return;
    const trimmed = name().trim();
    if (!trimmed) {
      errorMsg.set(L("Workspace name cannot be empty.", "请输入工作区名称。"));
      return;
    }
    creating.set(true);
    errorMsg.set(null);
    try {
      await store.workspaces.create({
        name: trimmed,
        path: customPathOpen() ? customPath() : undefined,
        seed_if_empty: template() === "starter",
      });
      store.shell.setNewWorkspaceModalOpen(false);
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : String(err));
    } finally {
      creating.set(false);
    }
  };

  return (
    <ModalDialog
      open={store.shell.isNewWorkspaceModalOpen()}
      testID="new-workspace-dialog"
      width={480}
      title={L("New Workspace", "新建工作区")}
      description={L(
        "Create an isolated workspace directory for workflows, tools, connections, and runs.",
        "创建独立的工作区目录，用于存放工作流、工具、连接和运行记录。",
      )}
      onOpenChange={(open) => {
        if (!open) handleClose();
      }}
    >
      <View style={{ gap: 16 }}>
        <Field
          label={L("Workspace Name", "工作区名称")}
          required
          error={errorMsg() ?? undefined}
        >
          <Input
            testID="new-ws-name-input"
            value={name()}
            placeholder={L("e.g. Ops Automation", "例如：运维自动化")}
            onChange={(val) => {
              name.set(val);
              if (errorMsg()) errorMsg.set(null);
            }}
            onSubmit={() => void handleSubmit()}
          />
        </Field>

        <Field
          label={L("Initial Content", "初始化内容")}
          description={
            template() === "blank"
              ? L(
                  "Creates an empty workspace inheriting your global models.",
                  "创建空白工作区，自动继承全局模型配置。",
                )
              : L(
                  "Includes starter workflows and sample tools for quick exploration.",
                  "预置示例工作流与示例工具，方便快速体验与参考。",
                )
          }
        >
          <Segmented
            fill
            value={template()}
            options={[
              {
                value: "blank",
                label: L("Blank workspace", "空白工作区"),
                testID: "new-ws-template-blank",
              },
              {
                value: "starter",
                label: L("Starter examples", "包含示例模板"),
                testID: "new-ws-template-starter",
              },
            ]}
            onChange={(val) => template.set(val)}
          />
        </Field>

        <View
          style={{
            gap: 8,
            paddingHorizontal: 12,
            paddingVertical: 10,
            borderRadius: corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: colors.line,
            backgroundColor: colors.inset,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <Text style={{ fontSize: 12.5, letterSpacing: tracking.meta, fontWeight: "500", color: colors.muted }}>
              {L("Directory Location", "存储目录")}
            </Text>
            <Button
              size="sm"
              variant="ghost"
              testID="new-ws-custom-path-toggle"
              label={
                customPathOpen()
                  ? L("Use default path", "恢复默认目录")
                  : L("Custom location", "更改目录")
              }
              onPress={() => {
                if (customPathOpen()) {
                  customPath.set("");
                  customPathOpen.set(false);
                } else {
                  customPathOpen.set(true);
                }
              }}
            />
          </View>

          <If
            when={customPathOpen()}
            else={
              <Text
                testID="new-ws-default-path-preview"
                style={{ fontFamily: mono, fontSize: 12.5, color: colors.faint, numberOfLines: 1 }}
              >
                {resolvedPreviewPath()}
              </Text>
            }
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Input
                testID="new-ws-path-input"
                value={customPath()}
                placeholder={resolvedPreviewPath()}
                onChange={(val) => {
                  customPath.set(val);
                  if (errorMsg()) errorMsg.set(null);
                }}
                onSubmit={() => void handleSubmit()}
                style={{ flex: 1 }}
              />
              <Button
                size="sm"
                variant="secondary"
                icon="folder"
                label={L("Choose…", "选择…")}
                onPress={() => void handleChooseDir()}
              />
            </View>
          </If>
        </View>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8 }}>
          <Button
            testID="new-ws-cancel"
            variant="ghost"
            label={L("Cancel", "取消")}
            disabled={creating()}
            onPress={handleClose}
          />
          <Button
            testID="new-ws-submit"
            variant="primary"
            icon="plus"
            label={L("Create Workspace", "创建工作区")}
            loading={creating()}
            disabled={!name().trim() || creating()}
            onPress={() => void handleSubmit()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
