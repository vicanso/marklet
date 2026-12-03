import { signal, Text, View } from "nsh";
import { L } from "../lib/i18n";
import type { CitationRecord, SourceRecord, StepExecutionRecord } from "../store/types";
import {
  alpha,
  Badge,
  Button,
  cardEdge,
  CodeBlock,
  colors,
  corner,
  IconButton,
  type IconName,
  mono,
  Popover,
  tints,
} from "../ui";

const CITATION_TOKEN_RE = /\[S(\d+)\]/g;

export function extractCitationIds(text: string): string[] {
  const seen = new Set<string>();
  const ordered: string[] = [];
  if (!text) return ordered;
  for (const match of text.matchAll(CITATION_TOKEN_RE)) {
    const id = `S${match[1]}`;
    if (!seen.has(id)) {
      seen.add(id);
      ordered.push(id);
    }
  }
  return ordered;
}

export function collectRunSourcesMap(steps: StepExecutionRecord[]): Map<string, SourceRecord> {
  const map = new Map<string, SourceRecord>();
  for (const step of steps) {
    for (const tc of step.tool_calls ?? []) {
      for (const src of tc.sources ?? []) {
        if (src?.id && src.kind !== "unknown") {
          map.set(src.id, src);
        }
      }
    }
    for (const cit of step.citations ?? []) {
      if (cit.valid && cit.source?.id && cit.source.kind !== "unknown" && !map.has(cit.id)) {
        map.set(cit.id, cit.source);
      }
    }
  }
  return map;
}

function unknownSource(id: string): SourceRecord {
  return { id, kind: "unknown", retrieved_at: "" };
}

function stringifyStepScanText(step: StepExecutionRecord): string {
  const jsonPart =
    step.output_json !== undefined && step.output_json !== null
      ? (() => {
          try {
            return JSON.stringify(step.output_json);
          } catch {
            return String(step.output_json);
          }
        })()
      : "";
  return `${step.output_text ?? ""}\n${jsonPart}`;
}

export function resolveStepCitations(
  step: StepExecutionRecord,
  allSteps: StepExecutionRecord[],
): CitationRecord[] {
  const sourcesMap = collectRunSourcesMap(allSteps);
  const byId = new Map<string, CitationRecord>();
  const ordered: CitationRecord[] = [];

  for (const cit of step.citations ?? []) {
    if (!cit?.id || byId.has(cit.id)) continue;
    const resolved =
      cit.valid && cit.source?.kind !== "unknown"
        ? cit
        : cit.valid && sourcesMap.get(cit.id)
          ? { id: cit.id, source: sourcesMap.get(cit.id)!, valid: true }
          : cit;
    byId.set(cit.id, resolved);
    ordered.push(resolved);
  }

  for (const id of extractCitationIds(stringifyStepScanText(step))) {
    if (byId.has(id)) continue;
    const src = sourcesMap.get(id);
    const rec: CitationRecord = src
      ? { id, source: src, valid: true }
      : { id, source: unknownSource(id), valid: false };
    byId.set(id, rec);
    ordered.push(rec);
  }

  return ordered;
}

export function resolveRunOutputCitations(
  markdown: string,
  steps: StepExecutionRecord[],
): CitationRecord[] {
  const sourcesMap = collectRunSourcesMap(steps);
  const stepCitationById = new Map<string, CitationRecord>();
  for (const step of steps) {
    for (const cit of step.citations ?? []) {
      if (cit?.id) {
        stepCitationById.set(cit.id, cit);
      }
    }
  }

  const textIds = extractCitationIds(markdown);
  if (textIds.length > 0) {
    return textIds.map((id) => {
      const recorded = stepCitationById.get(id);
      if (recorded) return recorded;
      const src = sourcesMap.get(id);
      return src
        ? { id, source: src, valid: true }
        : { id, source: unknownSource(id), valid: false };
    });
  }

  for (let idx = steps.length - 1; idx >= 0; idx -= 1) {
    const cits = steps[idx]?.citations;
    if (cits && cits.length > 0) {
      return cits;
    }
  }
  return [];
}

function sourceKindIcon(kind: string): IconName {
  if (kind === "sql") return "server";
  if (kind === "http") return "globe";
  if (kind === "files") return "folder";
  if (kind === "knowledge") return "document";
  return "info";
}

function chipSummaryLabel(cit: CitationRecord): string {
  if (!cit.valid || cit.source.kind === "unknown") {
    return `[${cit.id}] ${L("Invalid", "无效")}`;
  }
  const title = cit.source.title?.trim() || cit.source.path?.trim() || cit.source.connection?.trim();
  if (!title) return `[${cit.id}]`;
  const clipped = title.length > 24 ? `${title.slice(0, 23)}…` : title;
  return `[${cit.id}] ${clipped}`;
}

function MetadataLine(props: { label: string; value: string; monospace?: boolean }) {
  return (
    <View style={{ flexDirection: "row", gap: 8, alignItems: "baseline" }}>
      <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint, minWidth: 68 }}>
        {props.label}
      </Text>
      <Text
        style={{
          flex: 1,
          fontSize: 12,
          fontFamily: props.monospace ? mono : undefined,
          color: colors.text,
          numberOfLines: 2,
        }}
      >
        {props.value}
      </Text>
    </View>
  );
}

function CitationChip(props: { citation: CitationRecord; testIdPrefix: string }) {
  const open = signal(false);

  const chipLabel = () => chipSummaryLabel(props.citation);
  const src = () => props.citation.source;
  const isValid = () => props.citation.valid && props.citation.source.kind !== "unknown";

  return (
    <Popover
      open={open()}
      onOpenChange={(next) => open.set(next)}
      placement="top"
      align="start"
      minWidth={300}
      maxWidth={440}
      padding={12}
      testID={`${props.testIdPrefix}-popover-${props.citation.id}`}
      contentTestID={`${props.testIdPrefix}-popover-content-${props.citation.id}`}
      accessibilityLabel={L(
        `Citation ${props.citation.id} source details`,
        `引用 ${props.citation.id} 来源详情`,
      )}
      trigger={
        <Button
          size="sm"
          variant={isValid() ? "outline" : "danger"}
          icon={isValid() ? sourceKindIcon(src().kind) : "alert"}
          expanded={open()}
          hasPopup
          label={chipLabel()}
          testID={`${props.testIdPrefix}-${props.citation.id}`}
          accessibilityLabel={
            isValid()
              ? L(`Inspect source ${props.citation.id}`, `查看引用 ${props.citation.id}`)
              : L(`Invalid citation ${props.citation.id}`, `无效引用 ${props.citation.id}`)
          }
        />
      }
    >
      <View style={{ gap: 8 }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap", flex: 1 }}>
            <Text style={{ fontFamily: mono, fontSize: 12.5, fontWeight: "600", color: isValid() ? colors.text : colors.danger }}>
              {`[${props.citation.id}]`}
            </Text>
            <Badge
              size="sm"
              variant={isValid() ? "info" : "danger"}
              label={isValid() ? src().kind : L("Unresolved", "未解析")}
            />
            <If when={Boolean(src().connection)}>
              <Badge size="sm" variant="neutral" label={src().connection!} />
            </If>
            <If when={src().score !== undefined && src().score !== null && Number.isFinite(src().score)}>
              <Badge size="sm" variant="accent" label={Number(src().score).toFixed(2)} />
            </If>
          </View>
          <IconButton
            icon="close"
            size="sm"
            label={L("Close", "关闭")}
            testID={`${props.testIdPrefix}-close-${props.citation.id}`}
            onPress={() => open.set(false)}
          />
        </View>

        <If
          when={isValid()}
          else={
            <View
              style={{
                padding: 8,
                borderRadius: corner.field,
                borderCurve: "continuous",
                backgroundColor: tints.danger,
              }}
            >
              <Text style={{ fontSize: 12, color: colors.danger }}>
                {L(
                  "This citation marker did not match any verified tool or knowledge source emitted during this step.",
                  "该引用标记未匹配到当前步骤工具调用或知识库检索返回的任何来源记录。",
                )}
              </Text>
            </View>
          }
        >
          <View style={{ gap: 5 }}>
            <If when={Boolean(src().title)}>
              <MetadataLine label={L("Title", "标题")} value={src().title!} />
            </If>
            <If when={Boolean(src().path)}>
              <MetadataLine label={L("Path", "路径")} value={src().path!} monospace />
            </If>
            <If when={Boolean(src().doc_id)}>
              <MetadataLine label={L("Doc ID", "文档 ID")} value={src().doc_id!} monospace />
            </If>
            <If when={Boolean(src().sheet)}>
              <MetadataLine label={L("Sheet", "工作表")} value={src().sheet!} monospace />
            </If>
            <If when={Boolean(src().url)}>
              <MetadataLine
                label="URL"
                value={`${src().method ? `${src().method} ` : ""}${src().url!}${src().status ? ` (${src().status})` : ""}`}
                monospace
              />
            </If>
            <If when={src().row_count !== undefined && src().row_count !== null}>
              <MetadataLine
                label={L("Rows", "返回行数")}
                value={`${src().row_count}${src().truncated ? L(" (truncated)", "（已截断）") : ""}`}
                monospace
              />
            </If>
            <If when={Boolean(src().updated_at || src().retrieved_at)}>
              <MetadataLine
                label={src().updated_at ? L("Updated", "更新时间") : L("Retrieved", "检索时间")}
                value={src().updated_at ?? src().retrieved_at}
                monospace
              />
            </If>
            <If when={Boolean(src().statement)}>
              <View style={{ gap: 4, paddingTop: 2 }}>
                <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
                  SQL
                </Text>
                <CodeBlock text={src().statement!} />
              </View>
            </If>
            <If when={Boolean(src().snippet)}>
              <View
                style={{
                  padding: 8,
                  borderRadius: corner.field,
                  borderCurve: "continuous",
                  borderWidth: 1,
                  borderColor: cardEdge(),
                  backgroundColor: alpha(colors.text, 0.025),
                }}
              >
                <Text style={{ fontSize: 12, color: colors.muted }}>{src().snippet!}</Text>
              </View>
            </If>
          </View>
        </If>
      </View>
    </Popover>
  );
}

export function CitationChipsRow(props: {
  citations: CitationRecord[];
  testIdPrefix: string;
  resetKey?: string;
}) {
  return (
    <If when={props.citations.length > 0}>
      <View
        testID={`${props.testIdPrefix}-row`}
        style={{
          flexDirection: "row",
          flexWrap: "wrap",
          alignItems: "center",
          gap: 6,
          paddingTop: 4,
        }}
      >
        <Text style={{ fontSize: 11.5, fontWeight: "600", color: colors.faint }}>
          {L("Sources", "引用来源")}
        </Text>
        <Each of={props.citations} key={(c) => `${props.resetKey ?? props.testIdPrefix}:${c.id}`}>
          {(cit) => <CitationChip citation={cit()} testIdPrefix={props.testIdPrefix} />}
        </Each>
      </View>
    </If>
  );
}

export function RunCitationChips(props: {
  markdown: string;
  steps: StepExecutionRecord[];
  testIdPrefix: string;
  resetKey?: string;
}) {
  const resolved = () => resolveRunOutputCitations(props.markdown, props.steps);
  return <CitationChipsRow citations={resolved()} testIdPrefix={props.testIdPrefix} resetKey={props.resetKey} />;
}

export function StepCitationChips(props: {
  step: StepExecutionRecord;
  allSteps: StepExecutionRecord[];
  testIdPrefix: string;
}) {
  const resolved = () => resolveStepCitations(props.step, props.allSteps);
  return <CitationChipsRow citations={resolved()} testIdPrefix={props.testIdPrefix} />;
}
