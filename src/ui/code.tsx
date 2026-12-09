import { type JSX, Text, token, View, type ViewStyle } from "nsh";
import {
  DiffView,
  Editor as BaseEditor,
  type EditorDiagnostic,
  type EditorRef,
  TextView as BaseTextView,
} from "nsh/base";
import { cardEdge } from "./settings";
import { alpha, colors, mono, tints } from "./theme";
import { corner } from "./tokens";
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

/** Inline structured text/JSON diff viewer backed by `nsh/base`'s `DiffView`. */
export function JsonDiffBlock(props: {
  oldValue: string;
  newValue: string;
  language?: string;
  layout?: "unified" | "split";
  maxHeight?: number;
  testID?: string;
}) {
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
        styles={{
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
        }}
      />
    </View>
  );
}

export type { EditorDiagnostic };
