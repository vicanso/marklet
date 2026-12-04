import { signal, Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { formatLocalClock } from "../../lib/time";
import {
  deleteKnowledgeDocument,
  reindexKnowledgeConnection,
  searchKnowledgePreview,
  upsertKnowledgeDocument,
} from "../../store/appStore";
import type {
  ConnectionConfig,
  KnowledgeIndexStatus,
  KnowledgeSearchHit,
} from "../../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  IconButton,
  Indicator,
  Input,
  mono,
  SearchField,
  Textarea,
  tints,
} from "../../ui";

function indexStateIndicator(state?: string) {
  if (state === "indexing") return "running" as const;
  if (state === "error") return "error" as const;
  return "done" as const;
}

function formatIndexedTimestamp(raw?: string | null): string {
  if (!raw || !raw.trim()) return L("Not indexed yet", "尚未索引");
  const clock = formatLocalClock(raw);
  if (clock) return clock;
  return raw;
}

export function KnowledgeConnectionPanel(props: {
  connection: ConnectionConfig;
  status: KnowledgeIndexStatus | null;
  testIdPrefix: string;
}) {
  const reindexing = signal(false);
  const query = signal("");
  const searching = signal(false);
  const searchError = signal<string | null>(null);
  const searchRan = signal(false);
  const hits = signal<KnowledgeSearchHit[]>([]);
  const totalHits = signal(0);

  const showAddDoc = signal(false);
  const docId = signal("");
  const docTitle = signal("");
  const docContent = signal("");
  const docSourceUrl = signal("");
  const savingDoc = signal(false);
  const docError = signal<string | null>(null);
  const deletingDocId = signal<string | null>(null);

  const prefix = () => props.testIdPrefix;
  const docCount = () => props.status?.doc_count ?? 0;
  const chunkCount = () => props.status?.chunk_count ?? 0;
  const failures = () => props.status?.failures ?? [];

  const handleReindex = async () => {
    if (reindexing()) return;
    reindexing.set(true);
    searchError.set(null);
    try {
      await reindexKnowledgeConnection(props.connection.name);
    } catch (err) {
      searchError.set(err instanceof Error ? err.message : String(err));
    } finally {
      reindexing.set(false);
    }
  };

  const handleSearch = async () => {
    const q = query().trim();
    if (!q || searching()) return;
    searching.set(true);
    searchError.set(null);
    try {
      const res = await searchKnowledgePreview(props.connection.name, {
        query: q,
        top_k: 5,
      });
      hits.set(res.hits ?? []);
      totalHits.set(res.total_hits ?? 0);
      searchRan.set(true);
    } catch (err) {
      searchError.set(err instanceof Error ? err.message : String(err));
    } finally {
      searching.set(false);
    }
  };

  const handleUpsertDoc = async () => {
    if (savingDoc()) return;
    docError.set(null);
    const id = docId().trim();
    const title = docTitle().trim();
    const content = docContent().trim();
    if (!id || !title || !content) {
      docError.set(
        L("Document ID, title, and content are required.", "请填写文档 ID、标题和正文内容。"),
      );
      return;
    }
    savingDoc.set(true);
    try {
      await upsertKnowledgeDocument(props.connection.name, {
        doc_id: id,
        title,
        content,
        source_url: docSourceUrl().trim() || undefined,
      });
      docId.set("");
      docTitle.set("");
      docContent.set("");
      docSourceUrl.set("");
      showAddDoc.set(false);
      if (query().trim()) {
        await handleSearch();
      }
    } catch (err) {
      docError.set(err instanceof Error ? err.message : String(err));
    } finally {
      savingDoc.set(false);
    }
  };

  const handleDeleteDoc = async (targetDocId: string) => {
    if (deletingDocId()) return;
    deletingDocId.set(targetDocId);
    try {
      await deleteKnowledgeDocument(props.connection.name, targetDocId);
      if (query().trim()) {
        await handleSearch();
      }
    } catch (err) {
      searchError.set(err instanceof Error ? err.message : String(err));
    } finally {
      deletingDocId.set(null);
    }
  };

  return (
    <View
      testID={`${prefix()}-panel`}
      style={{
        padding: 12,
        gap: 10,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.02),
      }}
    >
      {/* Index Status Header + Reindex Button */}
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 8,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <Indicator status={indexStateIndicator(props.status?.state)} />
          <View testID={`${prefix()}-doc-count`}>
            <Badge
              size="sm"
              variant="neutral"
              label={L(`${docCount()} docs`, `${docCount()} 篇文档`)}
            />
          </View>
          <View testID={`${prefix()}-chunk-count`}>
            <Badge
              size="sm"
              variant="neutral"
              label={L(`${chunkCount()} chunks`, `${chunkCount()} 个分块`)}
            />
          </View>
          <If when={Boolean(props.connection.embedding_model)}>
            <Badge
              size="sm"
              variant="info"
              label={L(
                `Hybrid: ${props.connection.embedding_model!}`,
                `混合检索: ${props.connection.embedding_model!}`,
              )}
            />
          </If>
          <Text
            testID={`${prefix()}-last-indexed`}
            style={{ fontSize: 11.5, color: colors.faint, fontVariant: ["tabular-nums"] }}
          >
            {L(
              `Last indexed: ${formatIndexedTimestamp(props.status?.last_indexed_at)}`,
              `最近索引：${formatIndexedTimestamp(props.status?.last_indexed_at)}`,
            )}
          </Text>
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <If when={props.connection.access === "read_write"}>
            <Button
              size="sm"
              variant="ghost"
              icon="plus"
              label={L("Add doc", "录入文档")}
              testID={`${prefix()}-toggle-upsert-btn`}
              onPress={() => showAddDoc.update((v) => !v)}
            />
          </If>
          <Button
            size="sm"
            variant="secondary"
            icon="refresh"
            label={L("Reindex", "重建索引")}
            loading={reindexing()}
            testID={`${prefix()}-reindex-btn`}
            onPress={() => void handleReindex()}
          />
        </View>
      </View>

      {/* Extraction Failures */}
      <If when={failures().length > 0}>
        <View
          testID={`${prefix()}-failures`}
          style={{
            padding: 9,
            gap: 4,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: alpha(colors.danger, 0.35),
            backgroundColor: tints.danger,
          }}
        >
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.danger }}>
            {L(
              `${failures().length} extraction failure(s)`,
              `${failures().length} 个文档解析失败`,
            )}
          </Text>
          <Each of={failures()} key={(f) => `${f.path}:${f.error}`}>
            {(fail) => (
              <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.danger }}>
                {`${fail().path}: ${fail().error}`}
              </Text>
            )}
          </Each>
        </View>
      </If>

      <If when={docCount() === 0 && failures().length === 0 && !showAddDoc() && !searchRan()}>
        <Text
          testID={`${prefix()}-empty-hint`}
          style={{ fontSize: 12, color: colors.faint }}
        >
          {L(
            "No documents indexed yet — place files in the source folder or click Add doc.",
            "知识库暂无文档，可将文件放入源目录或点击「录入文档」添加。",
          )}
        </Text>
      </If>

      {/* Optional Read-Write Document Upsert Form */}
      <If when={props.connection.access === "read_write" && showAddDoc()}>
        <View
          testID={`${prefix()}-upsert-form`}
          style={{
            padding: 10,
            gap: 8,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: cardEdge(),
            backgroundColor: colors.surface,
          }}
        >
          <View style={{ flexDirection: "row", gap: 8 }}>
            <View style={{ flex: 1 }}>
              <Field label={L("Doc ID", "文档 ID")} required>
                <Input
                  testID={`${prefix()}-doc-id-input`}
                  value={docId()}
                  placeholder="faq_refund"
                  onChange={(v) => docId.set(v)}
                />
              </Field>
            </View>
            <View style={{ flex: 1 }}>
              <Field label={L("Title", "标题")} required>
                <Input
                  testID={`${prefix()}-doc-title-input`}
                  value={docTitle()}
                  placeholder={L("Refund SLA", "退款时效说明")}
                  onChange={(v) => docTitle.set(v)}
                />
              </Field>
            </View>
          </View>
          <Field label={L("Markdown Content", "Markdown 正文")} required>
            <Textarea
              testID={`${prefix()}-doc-content-input`}
              value={docContent()}
              minHeight={72}
              placeholder={L("Enter policy or FAQ text…", "输入政策说明或 FAQ 内容…")}
              onChange={(v) => docContent.set(v)}
            />
          </Field>
          <If when={Boolean(docError())}>
            <Text style={{ fontSize: 12, color: colors.danger }}>{docError()!}</Text>
          </If>
          <View style={{ flexDirection: "row", justifyContent: "flex-end", gap: 6 }}>
            <Button
              size="sm"
              variant="ghost"
              label={L("Cancel", "取消")}
              onPress={() => showAddDoc.set(false)}
            />
            <Button
              size="sm"
              variant="primary"
              icon="save"
              label={L("Save document", "写入并索引")}
              loading={savingDoc()}
              testID={`${prefix()}-save-doc-btn`}
              onPress={() => void handleUpsertDoc()}
            />
          </View>
        </View>
      </If>

      {/* Try-Search Box */}
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <SearchField
          testID={`${prefix()}-search-input`}
          value={query()}
          placeholder={L(
            "Try search (e.g. 退款几天到账 or shipping SLA)…",
            "试搜知识库（例如：退款几天到账）…",
          )}
          hint
          loading={searching()}
          onChange={(v) => query.set(v)}
          onSubmit={() => void handleSearch()}
          onClear={() => {
            query.set("");
            hits.set([]);
            totalHits.set(0);
            searchRan.set(false);
            searchError.set(null);
          }}
          style={{ flex: 1 }}
        />
        <Button
          size="sm"
          variant="primary"
          icon="search"
          label={L("Try Search", "试搜")}
          loading={searching()}
          disabled={!query().trim()}
          testID={`${prefix()}-search-btn`}
          onPress={() => void handleSearch()}
        />
      </View>

      <If when={Boolean(searchError())}>
        <Text testID={`${prefix()}-search-error`} style={{ fontSize: 12, color: colors.danger }}>
          {searchError()!}
        </Text>
      </If>

      {/* Search Preview Results */}
      <If when={searchRan()}>
        <View testID={`${prefix()}-search-results`} style={{ gap: 6 }}>
          <Text style={{ fontSize: 11.5, color: colors.muted, fontVariant: ["tabular-nums"] }}>
            {L(`${totalHits()} hit(s)`, `命中 ${totalHits()} 条片段`)}
          </Text>
          <If
            when={hits().length > 0}
            else={
              <Text style={{ fontSize: 12.5, color: colors.faint }}>
                {L("No matching passages found.", "未检索到匹配的文档片段。")}
              </Text>
            }
          >
            <Each of={hits()} key={(h) => `${h.doc_id}:${h.chunk_id}`}>
              {(hit, idx) => (
                <View
                  testID={`${prefix()}-hit-${idx()}`}
                  style={{
                    padding: 9,
                    gap: 4,
                    borderRadius: corner.icon,
                    borderCurve: "continuous",
                    borderWidth: 1,
                    borderColor: cardEdge(),
                    backgroundColor: colors.surface,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                    <Badge size="sm" variant="accent" label={`#${idx() + 1}`} />
                    <Text style={{ flex: 1, fontSize: 12.5, fontWeight: "600", color: colors.text, numberOfLines: 1 }}>
                      {hit().title || hit().doc_id}
                    </Text>
                    <Badge
                      size="sm"
                      variant="info"
                      label={L(`score ${hit().score.toFixed(3)}`, `相关度 ${hit().score.toFixed(3)}`)}
                    />
                    <If when={props.connection.access === "read_write" && hit().path.includes("_ingested")}>
                      <IconButton
                        icon="trash"
                        size="sm"
                        label={L("Delete document", "删除文档")}
                        disabled={deletingDocId() === hit().doc_id}
                        testID={`${prefix()}-delete-doc-${hit().doc_id}`}
                        onPress={() => void handleDeleteDoc(hit().doc_id)}
                      />
                    </If>
                  </View>
                  <Text style={{ fontFamily: mono, fontSize: 11.5, color: colors.muted, numberOfLines: 1 }}>
                    {hit().path}
                  </Text>
                  <Text style={{ fontSize: 12.5, lineHeight: 18, color: colors.text }}>
                    {hit().snippet}
                  </Text>
                </View>
              )}
            </Each>
          </If>
        </View>
      </If>
    </View>
  );
}
