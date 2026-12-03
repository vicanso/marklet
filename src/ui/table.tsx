import type { JSX, TextStyle, ViewStyle } from "nsh";
import { Text } from "nsh";
import {
  type DataTableAlign,
  Table as BaseTable,
  TableBody as BaseTableBody,
  TableCaption as BaseTableCaption,
  TableCell as BaseTableCell,
  TableFooter as BaseTableFooter,
  TableHead as BaseTableHead,
  TableHeader as BaseTableHeader,
  TableRow as BaseTableRow,
} from "nsh/base";
import { L } from "../lib/i18n";
import { cardEdge } from "./settings";
import { alpha, colors, mono, tints } from "./theme";
import { corner, fill, font, leading, space, touch } from "./tokens";

export const alignToText = (align?: DataTableAlign): "left" | "center" | "right" =>
  align === "center" ? "center" : align === "end" ? "right" : "left";

const alignToItems = (align?: DataTableAlign): "flex-start" | "center" | "flex-end" =>
  align === "center" ? "center" : align === "end" ? "flex-end" : "flex-start";

const tableCellFrameStyle = (
  align: DataTableAlign,
  width?: number,
  minWidth?: number,
  flex?: number,
  override?: ViewStyle,
): ViewStyle => ({
  flex: width === undefined ? (flex ?? 1) : undefined,
  width,
  minWidth: minWidth ?? 0,
  paddingHorizontal: space.lg,
  paddingVertical: space.md,
  justifyContent: "center",
  alignItems: alignToItems(align),
  ...override,
});

/** Semantic simple table wrapper for bounded structured summaries and SQL previews. */
export function Table(props: {
  accessibilityLabel?: string;
  bordered?: boolean;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}): JSX.Element {
  return (
    <BaseTable
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? L("Table", "表格")}
      style={{
        backgroundColor: colors.surface,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: props.bordered === false ? 0 : 1,
        borderColor: cardEdge(),
        overflow: "hidden",
        ...props.style,
      }}
    >
      {props.children}
    </BaseTable>
  );
}

export function TableHeader(props: { testID?: string; style?: ViewStyle; children?: JSX.Element }): JSX.Element {
  return (
    <BaseTableHeader
      testID={props.testID}
      style={{
        backgroundColor: colors.inset,
        borderBottomWidth: 1,
        borderBottomColor: cardEdge(),
        ...props.style,
      }}
    >
      {props.children}
    </BaseTableHeader>
  );
}

export function TableBody(props: { testID?: string; style?: ViewStyle; children?: JSX.Element }): JSX.Element {
  return (
    <BaseTableBody testID={props.testID} style={props.style}>
      {props.children}
    </BaseTableBody>
  );
}

export function TableFooter(props: { testID?: string; style?: ViewStyle; children?: JSX.Element }): JSX.Element {
  return (
    <BaseTableFooter
      testID={props.testID}
      style={{
        backgroundColor: colors.inset,
        borderTopWidth: 1,
        borderTopColor: cardEdge(),
        ...props.style,
      }}
    >
      {props.children}
    </BaseTableFooter>
  );
}

export function TableRow(props: {
  first?: boolean;
  selected?: boolean;
  striped?: boolean;
  hover?: boolean;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}): JSX.Element {
  return (
    <BaseTableRow
      testID={props.testID}
      hoverStyle={props.hover ? { backgroundColor: alpha(colors.text, fill.ghostHover / 2) } : undefined}
      style={{
        flexDirection: "row",
        alignItems: "center",
        minHeight: touch ? 42 : 34,
        borderTopWidth: props.first ? 0 : 1,
        borderTopColor: cardEdge(),
        backgroundColor: props.selected
          ? tints.accent
          : props.striped
            ? alpha(colors.text, 0.02)
            : "transparent",
        ...props.style,
      }}
    >
      {props.children}
    </BaseTableRow>
  );
}

export function TableHead(props: {
  label?: string;
  align?: DataTableAlign;
  numeric?: boolean;
  width?: number;
  minWidth?: number;
  flex?: number;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}): JSX.Element {
  const effectiveAlign = (): DataTableAlign => props.align ?? (props.numeric ? "end" : "start");
  return (
    <BaseTableHead
      testID={props.testID}
      style={tableCellFrameStyle(effectiveAlign(), props.width, props.minWidth, props.flex, props.style)}
    >
      <If when={props.label !== undefined}>
        <Text
          style={{
            fontSize: font.xs,
            lineHeight: leading.xs,
            fontWeight: "600",
            color: colors.muted,
            textAlign: alignToText(effectiveAlign()),
            numberOfLines: 1,
          }}
        >
          {props.label!}
        </Text>
      </If>
      {props.children}
    </BaseTableHead>
  );
}

export function TableCell(props: {
  label?: string | number;
  align?: DataTableAlign;
  numeric?: boolean;
  muted?: boolean;
  width?: number;
  minWidth?: number;
  flex?: number;
  numberOfLines?: number;
  textStyle?: TextStyle;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}): JSX.Element {
  const effectiveAlign = (): DataTableAlign => props.align ?? (props.numeric ? "end" : "start");
  return (
    <BaseTableCell
      testID={props.testID}
      style={tableCellFrameStyle(effectiveAlign(), props.width, props.minWidth, props.flex, props.style)}
    >
      <If when={props.label !== undefined}>
        <Text
          style={{
            fontFamily: props.numeric ? mono : undefined,
            fontVariant: props.numeric ? ["tabular-nums"] : undefined,
            fontSize: touch ? font.sm : font.xs + 1,
            lineHeight: touch ? leading.sm : leading.xs + 2,
            color: props.muted ? colors.muted : colors.text,
            textAlign: alignToText(effectiveAlign()),
            numberOfLines: props.numberOfLines ?? 1,
            ...props.textStyle,
          }}
        >
          {String(props.label!)}
        </Text>
      </If>
      {props.children}
    </BaseTableCell>
  );
}

export function TableCaption(props: {
  label?: string;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}): JSX.Element {
  return (
    <BaseTableCaption
      testID={props.testID}
      style={{
        paddingHorizontal: space.lg,
        paddingVertical: space.md,
        borderTopWidth: 1,
        borderTopColor: cardEdge(),
        backgroundColor: colors.inset,
        ...props.style,
      }}
    >
      <If when={props.label !== undefined}>
        <Text style={{ fontSize: font.xs, lineHeight: leading.xs, color: colors.muted }}>
          {props.label!}
        </Text>
      </If>
      {props.children}
    </BaseTableCaption>
  );
}

/** Bilingual full-width empty row for simple `Table` bodies. */
export function TableEmpty(props: { label?: string; testID?: string }): JSX.Element {
  return (
    <BaseTableRow
      testID={props.testID}
      style={{
        paddingHorizontal: space.lg,
        paddingVertical: space.xl,
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Text style={{ fontSize: font.sm, color: colors.faint }}>
        {props.label ?? L("No data", "暂无数据")}
      </Text>
    </BaseTableRow>
  );
}
