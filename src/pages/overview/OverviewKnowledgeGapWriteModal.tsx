import { effect, signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import type { KnowledgeGapGroup } from "../../store/types";
import {
  Button,
  colors,
  corner,
  Field,
  Icon,
  Input,
  ModalDialog,
  pushToast,
  SelectField,
  Textarea,
  tints,
} from "../../ui";

export function buildGapDocDefaults(gap: KnowledgeGapGroup): {
  docId: string;
  title: string;
  content: string;
} {
  const slug = gap.group_key
    .toLowerCase()
    .replace(/[^a-z0-9\u4e00-\u9fff]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  const docId = slug ? `gap-${slug}` : "gap-correction";
  const title = gap.sample_question.trim() || L("Knowledge Gap Correction", "知识缺口补充说明");
  const correctionBody = gap.latest_correction?.trim();
  const content = correctionBody
    ? `# ${title}\n\n${correctionBody}\n`
    : `# ${title}\n\n${L("Add authoritative policy or domain clarification here.", "在此补充权威规则或业务说明。")}\n`;
  return { docId, title, content };
}

export interface OverviewKnowledgeGapWriteModalProps {
  gap: KnowledgeGapGroup | null;
  onClose: () => void;
  onSaved?: () => void;
}

/** Human-approved dialog for writing a corrective Markdown doc to a read_write knowledge base connection. */
export function OverviewKnowledgeGapWriteModal(props: OverviewKnowledgeGapWriteModalProps) {
  const store = useWorkbenchStore();
  const selectedConnection = signal<string>("");
  const docId = signal("");
  const title = signal("");
  const content = signal("");
  const saving = signal(false);

  const writableKnowledgeConnections = () =>
    store.catalog.connections().filter((c) => c.kind === "knowledge" && c.access === "read_write");

  effect(() => {
    const gap = props.gap;
    if (!gap) return;
    const defaults = buildGapDocDefaults(gap);
    docId.set(defaults.docId);
    title.set(defaults.title);
    content.set(defaults.content);
    const writable = writableKnowledgeConnections();
    if (writable.length > 0 && !writable.some((c) => c.name === selectedConnection())) {
      selectedConnection.set(writable[0].name);
    } else if (writable.length === 0) {
      selectedConnection.set("");
    }
  });

  const handleConfirm = async () => {
    const gap = props.gap;
    const conn = selectedConnection();
    const id = docId().trim();
    const docTitle = title().trim();
    const body = content().trim();
    if (!gap || !conn || !id || !docTitle || !body || saving()) return;
    saving.set(true);
    try {
      const wsId = store.workspaces.activeWorkspaceId();
      await store.catalog.upsertKnowledgeDocument(
        conn,
        {
          doc_id: id,
          title: docTitle,
          content: body,
          resolve_gap_key: gap.group_key,
          feedback_ids: gap.feedback_ids,
        },
        wsId,
      );
      await store.quality.refreshKnowledgeGaps(wsId);
      props.onSaved?.();
      props.onClose();
    } catch (err) {
      pushToast({
        title: L("Failed to write knowledge document", "写入知识库文档失败"),
        description: err instanceof Error ? err.message : String(err),
        tone: "danger",
      });
    } finally {
      saving.set(false);
    }
  };

  const canSave = () =>
    Boolean(
      props.gap &&
        selectedConnection() &&
        docId().trim() &&
        title().trim() &&
        content().trim() &&
        !saving(),
    );

  return (
    <ModalDialog
      open={Boolean(props.gap)}
      testID="overview-gap-write-modal"
      width={540}
      title={L("Write correction to knowledge base", "写入纠正说明到知识库")}
      description={L(
        "Review and approve the Markdown article before indexing it into the workspace knowledge base and resolving matching feedback.",
        "请确认或编辑以下 Markdown 文档内容；确认后将索引至知识库并自动标记相关反馈为已解决。",
      )}
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
    >
      <View style={{ gap: 12 }}>
        <If when={writableKnowledgeConnections().length === 0}>
          <View
            testID="gap-write-no-rw-banner"
            style={{
              padding: 12,
              borderRadius: corner.item,
              borderWidth: 1,
              borderColor: colors.warn,
              backgroundColor: tints.warn,
              gap: 8,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="alert" size={14} tint={colors.warn} />
              <Text style={{ fontSize: 12.5, fontWeight: "600", color: colors.text }}>
                {L(
                  "No read_write knowledge base connection available",
                  "未配置可写入（read_write）的知识库连接",
                )}
              </Text>
            </View>
            <Text style={{ fontSize: 12, color: colors.muted }}>
              {L(
                "Configure a knowledge connection with access: read_write in Tools & Connections to write correction documents directly from Studio.",
                "请在“工具与连接”中为知识库连接启用 access: read_write 写入权限。",
              )}
            </Text>
            <View style={{ flexDirection: "row" }}>
              <Button
                size="sm"
                variant="outline"
                icon="plug"
                label={L("Open Tools & Connections", "前往工具与连接")}
                onPress={() => {
                  props.onClose();
                  store.shell.selectSection("tools");
                }}
              />
            </View>
          </View>
        </If>

        <If when={writableKnowledgeConnections().length > 0}>
          <>
            <Field label={L("Knowledge Base Connection", "目标知识库连接")}>
              <SelectField
                testID="gap-write-connection-select"
                accessibilityLabel={L("Knowledge Base Connection", "目标知识库连接")}
                value={selectedConnection() || null}
                items={writableKnowledgeConnections().map((c) => ({
                  value: c.name,
                  title: c.description ? `${c.name} — ${c.description}` : c.name,
                }))}
                onChange={(val) => selectedConnection.set(val ?? "")}
              />
            </Field>

            <Field
              label={L("Document ID", "文档 ID")}
              description={L("Stored as <doc_id>.md inside ingest_dir", "将保存为 ingest_dir/<doc_id>.md")}
            >
              <Input
                testID="gap-write-doc-id-input"
                accessibilityLabel={L("Document ID", "文档 ID")}
                value={docId()}
                onChange={(v) => docId.set(v)}
              />
            </Field>

            <Field label={L("Title", "文档标题")}>
              <Input
                testID="gap-write-title-input"
                accessibilityLabel={L("Document title", "文档标题")}
                value={title()}
                onChange={(v) => title.set(v)}
              />
            </Field>

            <Field label={L("Markdown Content", "Markdown 正文")}>
              <Textarea
                testID="gap-write-content-input"
                accessibilityLabel={L("Correction Markdown content", "纠正文档 Markdown 正文")}
                value={content()}
                onChange={(v) => content.set(v)}
              />
            </Field>
          </>
        </If>

        <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 8, paddingTop: 4 }}>
          <Button
            variant="ghost"
            label={L("Cancel", "取消")}
            testID="gap-write-cancel-btn"
            disabled={saving()}
            onPress={() => props.onClose()}
          />
          <Button
            variant="primary"
            icon="book-check"
            label={saving() ? L("Saving…", "写入中…") : L("Approve & Write to KB", "确认并写入知识库")}
            testID="gap-write-confirm-btn"
            loading={saving()}
            disabled={!canSave()}
            onPress={() => void handleConfirm()}
          />
        </View>
      </View>
    </ModalDialog>
  );
}
