import { effect, type JSX, signal, Text, token, View, type ViewStyle } from "nsh";
import {
  DiffView,
  type DiffStats,
  Editor as BaseEditor,
  type EditorDiagnostic,
  type EditorRef,
  Terminal as BaseTerminal,
  type TerminalRef,
  TextView as BaseTextView,
} from "nsh/base";
import { L } from "../lib/i18n";
import { cardEdge } from "./settings";
import { alpha, colors, mono, tints } from "./theme";
import { corner, tracking } from "./tokens";
import { resolveTsCompletions } from "./tsCompletions";

export { parseMarkletEnvDts, resolveTsCompletions } from "./tsCompletions";

/** Borderless code editor sitting flush on the page canvas, with optional TypeScript completions. */
export function CodeEditor(props: {
  value: string;
  onChange?: (value: string) => void;
  language?: string;
  readonly?: boolean;
  diagnostics?: EditorDiagnostic[];
  fontSize?: number;
  minHeight?: number;
  minRows?: number;
  maxRows?: number;
  placeholder?: string;
  accessibilityLabel?: string;
  backgroundColor?: string;
  completion?: boolean;
  typeDefinitions?: string;
  connectionOptions?: Array<{ name: string; kind?: string }>;
  flex?: boolean;
  testID?: string;
}) {
  let editorRef: EditorRef | null = null;
  const editorFontSize = () => props.fontSize ?? 13;
  const isTsLanguage = () => props.language === "typescript" || props.language === "ts";
  const completionEnabled = () => (props.completion ?? isTsLanguage()) && !props.readonly;
  const surfaceBg = () => props.backgroundColor ?? colors.background;

  return (
    <BaseEditor
      ref={(ref) => {
        editorRef = ref;
      }}
      testID={props.testID}
      value={props.value}
      language={props.language ?? "markdown"}
      readOnly={props.readonly}
      placeholder={props.placeholder}
      accessibilityLabel={props.accessibilityLabel}
      diagnostics={props.diagnostics}
      fontFamily={mono}
      fontSize={editorFontSize()}
      lineHeight={Math.round(editorFontSize() * 1.54)}
      softWrap
      minRows={props.minRows}
      maxRows={props.maxRows}
      completion={completionEnabled()}
      completionTriggerCharacters={completionEnabled() ? [".", '"', "'", ":"] : undefined}
      onCompletionRequest={
        completionEnabled()
          ? (req) => {
              if (!editorRef) return;
              const items = resolveTsCompletions({
                code: props.value,
                offset: req.offset,
                dtsText: props.typeDefinitions ?? "",
                connectionOptions: props.connectionOptions,
              });
              editorRef.presentCompletions(req.id, items, false);
            }
          : undefined
      }
      onChange={props.onChange ? ({ value }) => props.onChange?.(value) : undefined}
      style={{
        flex: props.flex ? 1 : undefined,
        minHeight: props.minHeight,
        backgroundColor: surfaceBg(),
      }}
      styles={{
        gutter: { backgroundColor: surfaceBg(), paddingHorizontal: 8 },
        lineNumber: { color: colors.faint },
        activeLineNumber: { color: colors.muted },
        line: { color: colors.text },
        activeLine: { backgroundColor: alpha(colors.text, 0.04) },
        selection: { backgroundColor: tints.info },
        content: { paddingVertical: 8 },
      }}
    />
  );
}

/** Readable prose view for workflow Markdown & streaming replies. */
export function MarkdownView(props: {
  markdown: string;
  streaming?: boolean;
  preserveLineBreaks?: boolean;
  streamingCaret?: JSX.Element;
}) {
  const options = () => {
    if (!props.streaming && !props.preserveLineBreaks) return undefined;
    return {
      ...(props.streaming ? { streaming: true } : {}),
      ...(props.preserveLineBreaks ? { preserveLineBreaks: true } : {}),
    };
  };
  const caret = () =>
    props.streamingCaret ??
    (props.streaming ? (
      <View
        style={{
          width: 2,
          height: 14,
          borderRadius: 1,
          backgroundColor: colors.accent,
          marginLeft: 2,
        }}
      />
    ) : undefined);

  return (
    <BaseTextView
      markdown={props.markdown}
      selectable
      links="open"
      codeBlockActions={[{ id: "copy" }]}
      options={options()}
      streamingCaret={caret()}
      styles={{
        root: { color: colors.text, fontSize: 14.5, lineHeight: 24 },
        paragraph: { color: colors.text, fontSize: 14.5, lineHeight: 24 },
        heading: { color: colors.text, fontWeight: "600" },
        code: {
          fontFamily: mono,
          fontSize: 13,
          color: colors.code,
          backgroundColor: alpha(colors.text, 0.07),
          paddingHorizontal: 4,
          borderRadius: 4,
        },
        codeBlock: {
          backgroundColor: colors.inset,
          borderRadius: corner.field,
          borderColor: colors.line,
          borderWidth: 1,
          padding: 12,
        },
        codeBlockCode: {
          fontFamily: mono,
          fontSize: 12.5,
          lineHeight: 19,
          color: colors.code,
        },
        link: { color: token("link") },
      }}
    />
  );
}

/** Inset monospaced code/JSON block. */
export function CodeBlock(props: { text: string; style?: ViewStyle }) {
  return (
    <View
      selectable
      style={{
        padding: 12,
        borderRadius: corner.field,
        borderCurve: "continuous",
        backgroundColor: colors.inset,
        ...props.style,
      }}
    >
      <Text style={{ fontFamily: mono, fontSize: 12.5, lineHeight: 19, color: colors.code }}>
        {props.text}
      </Text>
    </View>
  );
}

/** Computes line-level diff counts without mounting a `DiffView` (`DiffView.stats`). */
export function computeDiffStats(oldValue: string, newValue: string): DiffStats {
  return DiffView.stats(oldValue, newValue);
}

/** Parse `+added`, `-deleted`, and `@@` hunk counts directly from a unified diff string. */
export function parseUnifiedDiffStats(unifiedDiff: string): {
  added: number;
  deleted: number;
  hunks: number;
} {
  let added = 0;
  let deleted = 0;
  let hunks = 0;
  if (!unifiedDiff) return { added, deleted, hunks };
  for (const line of unifiedDiff.split(/\r?\n/)) {
    if (line.startsWith("@@")) {
      hunks += 1;
    } else if (line.startsWith("+") && !line.startsWith("+++")) {
      added += 1;
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      deleted += 1;
    }
  }
  return { added, deleted, hunks };
}

function normalizeUnifiedPatch(patch: string, filePath?: string): string | null {
  const trimmed = patch.trim();
  if (!trimmed || !trimmed.includes("@@")) return null;
  if (trimmed.startsWith("diff --git ") || trimmed.startsWith("--- ")) {
    return patch;
  }
  const safePath = (filePath || "file").replace(/^\/+/, "");
  return `--- a/${safePath}\n+++ b/${safePath}\n${patch}`;
}

/** Shared DiffView styling for Marklet inset diff cards. */
function diffViewStyles() {
  return {
    side: { backgroundColor: colors.inset },
    gutter: { backgroundColor: colors.inset },
    lineNumber: { color: colors.faint },
    lineNumberAdded: { color: colors.up },
    lineNumberDeleted: { color: colors.danger },
    line: { color: colors.text },
    lineAdded: { backgroundColor: tints.up },
    lineDeleted: { backgroundColor: tints.danger },
    indicatorAdded: { color: colors.up },
    indicatorDeleted: { color: colors.danger },
    separator: { color: colors.faint, backgroundColor: alpha(colors.text, 0.03) },
  };
}

/** Inline structured text/JSON diff viewer backed by `nsh/base`'s `DiffView`. */
export function JsonDiffBlock(props: {
  oldValue: string;
  newValue: string;
  language?: string;
  layout?: "unified" | "split";
  maxHeight?: number;
  showStats?: boolean;
  testID?: string;
}) {
  const stats = () => computeDiffStats(props.oldValue, props.newValue);
  const showHeader = () => (props.showStats ?? true) && (stats().added > 0 || stats().deleted > 0);
  return (
    <View
      testID={props.testID}
      style={{
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.inset,
        maxHeight: props.maxHeight ?? 220,
        overflow: "hidden",
      }}
    >
      {() =>
        showHeader() ? (
          <View
            testID={props.testID ? `${props.testID}-stats` : undefined}
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              paddingHorizontal: 10,
              paddingVertical: 5,
              borderBottomWidth: 0.5,
              borderBottomColor: cardEdge(),
              backgroundColor: alpha(colors.text, 0.02),
            }}
          >
            <Text style={{ fontSize: 11.5, letterSpacing: tracking.meta, color: colors.faint }}>
              {L(`${stats().hunks} change${stats().hunks === 1 ? "" : "s"}`, `${stats().hunks} 处变更`)}
            </Text>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Text style={{ fontFamily: mono, fontSize: 11.5, fontWeight: "600", color: colors.up, fontVariant: ["tabular-nums"] }}>
                {`+${stats().added}`}
              </Text>
              <Text style={{ fontFamily: mono, fontSize: 11.5, fontWeight: "600", color: colors.danger, fontVariant: ["tabular-nums"] }}>
                {`-${stats().deleted}`}
              </Text>
            </View>
          </View>
        ) : null
      }
      <DiffView
        oldValue={props.oldValue}
        newValue={props.newValue}
        language={props.language ?? "json"}
        layout={props.layout ?? "unified"}
        lineNumbers
        softWrap
        contextLines={2}
        fontFamily={mono}
        fontSize={12}
        lineHeight={18}
        styles={diffViewStyles()}
      />
    </View>
  );
}

/** Multi-language file diff block supporting `before`/`after` pairs or `unified_diff` patch text. */
export function UnifiedDiffBlock(props: {
  filePath?: string;
  oldValue?: string | null;
  newValue?: string | null;
  patch?: string | null;
  language?: string;
  maxHeight?: number;
  testID?: string;
}) {
  const hasBeforeAfter = () =>
    (props.oldValue !== undefined && props.oldValue !== null) ||
    (props.newValue !== undefined && props.newValue !== null);
  const normalizedPatch = () =>
    props.patch ? normalizeUnifiedPatch(props.patch, props.filePath) : null;

  return (
    <View
      testID={props.testID}
      style={{
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: colors.inset,
        maxHeight: props.maxHeight ?? 260,
        overflow: "hidden",
      }}
    >
      {() => {
        if (hasBeforeAfter()) {
          return (
            <DiffView
              oldValue={props.oldValue ?? ""}
              newValue={props.newValue ?? ""}
              language={props.language ?? props.filePath ?? "text"}
              layout="unified"
              lineNumbers
              softWrap
              contextLines={2}
              fontFamily={mono}
              fontSize={12}
              lineHeight={18}
              styles={diffViewStyles()}
            />
          );
        }
        const patchStr = normalizedPatch();
        if (patchStr) {
          return (
            <DiffView
              patch={patchStr}
              language={props.language ?? props.filePath ?? "text"}
              layout="unified"
              lineNumbers
              softWrap
              contextLines={2}
              fontFamily={mono}
              fontSize={12}
              lineHeight={18}
              styles={diffViewStyles()}
            />
          );
        }
        const lines = (props.patch ?? "").split(/\r?\n/);
        return (
          <View selectable style={{ padding: 10, gap: 2 }}>
            <Each of={lines} key={(_, idx) => String(idx)}>
              {(line) => {
                const isAdd = () => line().startsWith("+") && !line().startsWith("+++");
                const isDel = () => line().startsWith("-") && !line().startsWith("---");
                const isHunk = () => line().startsWith("@@");
                return (
                  <Text
                    style={{
                      fontFamily: mono,
                      fontSize: 12,
                      lineHeight: 18,
                      color: isAdd()
                        ? colors.up
                        : isDel()
                          ? colors.danger
                          : isHunk()
                            ? colors.info
                            : colors.code,
                      backgroundColor: isAdd()
                        ? tints.up
                        : isDel()
                          ? tints.danger
                          : "transparent",
                    }}
                  >
                    {line() || " "}
                  </Text>
                );
              }}
            </Each>
          </View>
        );
      }}
    </View>
  );
}

/** Read-only ANSI terminal output viewer wrapping `nsh/base`'s `Terminal` for background service logs. */
export function LogTerminal(props: {
  lines: string[];
  maxHeight?: number;
  minHeight?: number;
  scrollback?: number;
  accessibilityLabel?: string;
  testID?: string;
  style?: ViewStyle;
}) {
  const termRef = signal<TerminalRef | null>(null);
  let writtenLines: string[] = [];
  const normalizeLine = (line: string) => line.replace(/\r?\n/g, "\r\n");

  effect(() => {
    const ref = termRef();
    const next = props.lines;
    if (!ref) return;

    const isAppendOnly =
      next.length >= writtenLines.length &&
      writtenLines.every((prev, idx) => prev === next[idx]);

    if (isAppendOnly) {
      if (next.length > writtenLines.length) {
        const delta = next
          .slice(writtenLines.length)
          .map((line) => `${normalizeLine(line)}\r\n`)
          .join("");
        ref.write(delta);
      }
    } else {
      ref.reset();
      if (next.length > 0) {
        const full = next.map((line) => `${normalizeLine(line)}\r\n`).join("");
        ref.write(full);
      }
    }
    writtenLines = next.slice();
  });

  const computedHeight = () =>
    Math.min(props.maxHeight ?? 200, Math.max(props.minHeight ?? 64, props.lines.length * 19 + 16));

  return (
    <View
      testID={props.testID}
      style={{
        height: computedHeight(),
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.line,
        backgroundColor: colors.inset,
        paddingHorizontal: 10,
        paddingVertical: 6,
        overflow: "hidden",
        ...props.style,
      }}
    >
      <BaseTerminal
        ref={(ref) => {
          writtenLines = [];
          termRef.set(ref);
        }}
        readOnly
        scrollback={props.scrollback ?? 2000}
        fontFamily={mono}
        fontSize={12.5}
        lineHeight={19}
        accessibilityLabel={props.accessibilityLabel ?? L("Service output log", "服务输出日志")}
        palette={{
          background: colors.inset,
          foreground: colors.code,
        }}
        style={{ flex: 1 }}
      />
    </View>
  );
}

export type { DiffStats, EditorDiagnostic };
