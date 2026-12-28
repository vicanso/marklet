import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { useWorkbenchStore } from "../../store/workbenchStore";
import {
  alpha,
  Button,
  cardEdge,
  colors,
  corner,
  Field,
  IconButton,
  Input,
  SelectField,
  type SelectOption,
} from "../../ui";
import type { KnowledgeSourceDraft } from "./connectionHelpers";

export function KnowledgeBasicFields(props: {
  sources: KnowledgeSourceDraft[];
  ingestDir: string;
  embeddingModel: string | null;
  onSourcesChange: (next: KnowledgeSourceDraft[]) => void;
  onIngestDirChange: (v: string) => void;
  onEmbeddingModelChange: (v: string | null) => void;
}) {
  const store = useWorkbenchStore();
  const embeddingModelItems = (): SelectOption[] => {
    const items: SelectOption[] = [
      {
        value: "__none__",
        title: L("None (BM25 CJK + ASCII full-text only)", "不使用向量模型（仅 BM25 中英文全文检索）"),
      },
    ];
    const embedModels = store.catalog.models().filter((m) => m.kind === "embedding");
    for (const m of embedModels) {
      items.push({
        value: m.name,
        title: `${m.name} (${m.model_id})`,
      });
    }
    const cur = props.embeddingModel?.trim();
    if (cur && cur !== "__none__" && !items.some((i) => i.value === cur)) {
      items.push({
        value: cur,
        title: L(`${cur} (not found or non-embedding)`, `${cur}（未找到或非向量模型）`),
      });
    }
    return items;
  };

  const updateSourceAt = (index: number, patch: Partial<KnowledgeSourceDraft>) => {
    const next = props.sources.map((src, i) => (i === index ? { ...src, ...patch } : src));
    props.onSourcesChange(next);
  };

  const removeSourceAt = (index: number) => {
    if (props.sources.length <= 1) return;
    props.onSourcesChange(props.sources.filter((_, i) => i !== index));
  };

  const addSource = () => {
    props.onSourcesChange([
      ...props.sources,
      { path: "", includeText: "**/*.md, **/*.txt, **/*.pdf" },
    ]);
  };

  return (
    <View style={{ gap: 12 }}>
      <View style={{ gap: 8 }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <View style={{ flex: 1, gap: 2 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 3 }}>
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.text }}>
                {L("Document Sources", "知识库文档源目录")}
              </Text>
              <Text style={{ fontSize: 13, fontWeight: "500", color: colors.danger }}>*</Text>
            </View>
            <Text style={{ fontSize: 12, color: colors.faint }}>
              {L(
                "Indexes .md, .markdown, .txt, and .pdf files with incremental SHA-256 tracking.",
                "自动索引目录下的 .md、.markdown、.txt 和 .pdf 文档，按 SHA-256 增量更新。",
              )}
            </Text>
          </View>
          <Button
            size="sm"
            variant="secondary"
            icon="plus"
            label={L("Add source", "添加目录")}
            testID="conn-kb-add-source-btn"
            onPress={addSource}
          />
        </View>

        <Each of={props.sources} key={(_s, idx) => String(idx)}>
          {(src, idx) => (
            <View
              style={{
                padding: 10,
                gap: 8,
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: alpha(colors.text, 0.02),
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <View style={{ flex: 1, minWidth: 0 }}>
                  <Input
                    testID={`conn-kb-source-path-${idx()}`}
                    value={src().path}
                    placeholder="./knowledge"
                    accessibilityLabel={L("Source directory path", "文档源目录路径")}
                    onChange={(v) => updateSourceAt(idx(), { path: v })}
                  />
                </View>
                <If when={props.sources.length > 1}>
                  <IconButton
                    icon="trash"
                    size="sm"
                    label={L("Remove source", "移除目录")}
                    testID={`conn-kb-remove-source-${idx()}`}
                    onPress={() => removeSourceAt(idx())}
                  />
                </If>
              </View>
              <Input
                testID={`conn-kb-source-include-${idx()}`}
                value={src().includeText}
                placeholder="**/*.md, **/*.markdown, **/*.txt, **/*.pdf"
                accessibilityLabel={L("Include globs", "文件匹配规则")}
                onChange={(v) => updateSourceAt(idx(), { includeText: v })}
              />
            </View>
          )}
        </Each>
      </View>

      <Field
        label={L("Ingest Directory (optional)", "写入目录（可选）")}
        description={L(
          "Target directory for <c>.upsert writes when access is Read & Write (defaults to <first_source>/_ingested).",
          "读写模式下 <c>.upsert 写入的目录，留空则默认为首个源目录下的 _ingested。",
        )}
      >
        <Input
          testID="conn-kb-ingest-dir-input"
          value={props.ingestDir}
          placeholder="./knowledge/_ingested"
          onChange={props.onIngestDirChange}
        />
      </Field>

      <Field
        label={L("Embedding Model (optional)", "向量嵌入模型（可选）")}
        description={L(
          "Only models with kind: embedding appear here. Leave unset for fast CJK BM25-only retrieval.",
          "仅列出 kind 为 embedding 的向量模型；留空则仅使用 BM25 全文检索（支持中文分词）。",
        )}
      >
        <SelectField
          testID="conn-kb-embedding-model-select"
          value={props.embeddingModel || "__none__"}
          items={embeddingModelItems()}
          onChange={(v) => props.onEmbeddingModelChange(!v || v === "__none__" ? null : v)}
        />
      </Field>
    </View>
  );
}
