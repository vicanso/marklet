import type { JSX, ViewStyle } from "nsh";
import { Text } from "nsh";
import {
  DataTable as BaseDataTable,
  type DataTableAlign,
  type DataTableCell,
  type DataTableClasses,
  type DataTableColumn,
  type DataTableColumnGroup,
  type DataTableColumnMove,
  type DataTableColumnPress,
  type DataTableContextMenu,
  type DataTableHeaderCell,
  type DataTablePress,
  type DataTableRange,
  type DataTableRef,
  type DataTableSelection,
  type DataTableSort,
  type DataTableSortDirection,
  type DataTableStyles,
  type DataTableTarget,
} from "nsh/base";
import { L } from "../lib/i18n";
import { Empty } from "./layout";
import { cardEdge } from "./settings";
import { alignToText } from "./table";
import { alpha, colors, focusRing, mono, tints } from "./theme";
import { corner, fill, font, space, touch } from "./tokens";

export interface UiDataTableColumn extends DataTableColumn {
  /** Aligns end and renders cells in `mono` with `tabular-nums`. */
  numeric?: boolean;
}

export interface DataTableProps<T = Record<string, unknown>> {
  ref?: DataTableRef | ((ref: DataTableRef) => void);
  columns: UiDataTableColumn[];
  data: T[];
  rowCount?: number | null;
  dataStart?: number;
  rowClasses?: string[];
  cellClasses?: { row: number; column: number; class: string }[];
  rowHeight?: number;
  headerHeight?: number | null;
  groups?: DataTableColumnGroup[][];
  sort?: DataTableSort | null;
  rowSelectable?: boolean;
  columnSelectable?: boolean;
  cellSelectable?: boolean;
  cellRangeSelectable?: boolean;
  selectOnModifierPress?: boolean;
  selection?: DataTableSelection | null;
  loopSelection?: boolean;
  rowHeader?: boolean | null;
  accessibilityLabel?: string | null;
  stripe?: boolean;
  resizableColumns?: boolean;
  movableColumns?: boolean;
  loading?: boolean;
  hasMore?: boolean;
  loadMoreThreshold?: number;
  /** Render all cells in `mono` (or use `column.numeric` for numeric columns only). */
  monospace?: boolean;
  fontFamily?: string | null;
  fontSize?: number;
  scrollbar?: boolean;
  verticalScrollbar?: boolean | null;
  horizontalScrollbar?: boolean | null;
  bounces?: boolean;
  /** Optional explicit viewport height when not flexed inside a parent container. */
  height?: number;
  renderCell?: (value: DataTableCell) => JSX.Element;
  renderHeaderCell?: (value: DataTableHeaderCell) => JSX.Element;
  empty?: JSX.Element;
  emptyTitle?: string;
  emptyDescription?: string;
  loadingView?: JSX.Element;
  classes?: DataTableClasses;
  styles?: DataTableStyles;
  style?: ViewStyle;
  testID?: string;
  onSelectionChange?: (event: { selection: DataTableSelection | null }) => void;
  onRowPress?: (event: DataTablePress) => void;
  onColumnPress?: (event: DataTableColumnPress) => void;
  onDoublePress?: (event: { target: DataTableTarget }) => void;
  onRowActivate?: (event: { row: number }) => void;
  onContextMenu?: (event: DataTableContextMenu) => void;
  onSortChange?: (event: { sort: DataTableSort | null }) => void;
  onColumnResize?: (event: { key: string; width: number }) => void;
  onColumnMove?: (event: DataTableColumnMove) => void;
  onVisibleRowsChange?: (event: { range: DataTableRange }) => void;
  onVisibleColumnsChange?: (event: { range: DataTableRange }) => void;
  onLoadMore?: () => void;
}

function mergeStyles(base: DataTableStyles, overrides?: DataTableStyles): DataTableStyles {
  if (!overrides) return base;
  const out: DataTableStyles = { ...base };
  for (const key of Object.keys(overrides) as (keyof DataTableStyles)[]) {
    const ov = overrides[key];
    if (ov !== undefined) {
      out[key] = base[key] ? [base[key], ov] : ov;
    }
  }
  return out;
}

/**
 * Virtualized, keyboard-navigable data grid wrapping `nsh/base`'s `DataTable`
 * with Marklet surface/hairline tokens, `mono` numeric support, and bilingual empty state.
 */
export function DataTable<T = Record<string, unknown>>(props: DataTableProps<T>): JSX.Element {
  const rowH = () => props.rowHeight ?? (touch ? 40 : 32);
  const headerH = () => props.headerHeight ?? (touch ? 40 : 34);
  const cellFontSize = () => props.fontSize ?? (touch ? font.sm : font.xs + 1);

  const normalizedColumns = (): DataTableColumn[] =>
    props.columns.map((col) => ({
      ...col,
      align: col.align ?? (col.numeric ? "end" : undefined),
    }));

  const hasNumericColumns = () => props.columns.some((col) => Boolean(col.numeric));

  const resolvedHeight = () => {
    if (props.height !== undefined) return props.height;
    if (props.style && (props.style.height !== undefined || props.style.flex !== undefined)) {
      return undefined;
    }
    const count = props.rowCount ?? props.data.length;
    if (count === 0) return 180;
    return Math.min(360, headerH() + count * rowH() + 2);
  };

  const baseStyles = (): DataTableStyles => ({
    root: {
      backgroundColor: colors.surface,
      borderRadius: corner.field,
      borderCurve: "continuous",
      borderWidth: 1,
      borderColor: cardEdge(),
      overflow: "hidden",
    },
    header: {
      backgroundColor: colors.inset,
      borderBottomWidth: 1,
      borderBottomColor: cardEdge(),
    },
    groupCell: {
      color: colors.muted,
      fontSize: font.xs,
      fontWeight: "600",
      paddingHorizontal: space.lg,
    },
    headerCell: {
      color: colors.muted,
      fontSize: font.xs,
      fontWeight: "600",
      paddingHorizontal: space.lg,
    },
    headerContent: { gap: space.xs },
    headerCellDragging: { backgroundColor: alpha(colors.text, fill.rest) },
    headerCellSorted: { color: colors.text },
    headerCellSelected: { backgroundColor: alpha(colors.text, fill.rest), color: colors.text },
    sortIndicator: { color: colors.faint },
    sortAscending: { color: colors.accent },
    sortDescending: { color: colors.accent },
    resizeHandle: { backgroundColor: cardEdge() },
    moveIndicator: { backgroundColor: colors.accent },
    row: {
      backgroundColor: colors.surface,
      borderBottomWidth: 0.5,
      borderBottomColor: cardEdge(),
    },
    rowOdd: { backgroundColor: alpha(colors.text, 0.02) },
    rowHover: { backgroundColor: alpha(colors.text, fill.ghostHover / 2) },
    rowSelected: { backgroundColor: tints.accent },
    rowActive: { backgroundColor: alpha(colors.text, fill.menuOpen) },
    cell: {
      color: colors.text,
      paddingHorizontal: space.lg,
    },
    cellSelected: { backgroundColor: tints.accent },
    cellActive: { backgroundColor: alpha(colors.text, fill.menuOpen) },
    cellColumnSelected: { backgroundColor: alpha(colors.text, 0.03) },
    rowHeader: {
      backgroundColor: colors.inset,
      color: colors.faint,
      fontFamily: mono,
      fontSize: font.xs,
      borderRightWidth: 1,
      borderRightColor: cardEdge(),
    },
    rowHeaderHighlighted: {
      color: colors.text,
      backgroundColor: alpha(colors.text, fill.rest),
    },
    rowHeaderCorner: {
      backgroundColor: colors.inset,
      borderRightWidth: 1,
      borderRightColor: cardEdge(),
    },
    fixedEdge: {
      borderRightWidth: 1,
      borderRightColor: colors.line,
    },
    selectionFill: { backgroundColor: tints.info },
    selectionOutline: { borderColor: colors.info, borderWidth: 1 },
    empty: {
      padding: space.xl,
      alignItems: "center",
      justifyContent: "center",
    },
  });

  const resolvedRenderCell = () => {
    if (props.renderCell) return props.renderCell;
    if (!hasNumericColumns()) return undefined;
    return (cell: DataTableCell) => {
      const col = props.columns[cell.column];
      const numeric = Boolean(col?.numeric);
      const align = col?.align ?? (numeric ? "end" : "start");
      return (
        <Text
          style={{
            width: "100%",
            fontFamily: numeric || props.monospace ? mono : (props.fontFamily ?? undefined),
            fontVariant: numeric ? ["tabular-nums"] : undefined,
            fontSize: cellFontSize(),
            color: colors.text,
            textAlign: alignToText(align),
            numberOfLines: 1,
          }}
        >
          {cell.text}
        </Text>
      );
    };
  };

  return (
    <BaseDataTable
      ref={props.ref}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? L("Data table", "数据表格")}
      columns={normalizedColumns()}
      data={props.data}
      rowCount={props.rowCount}
      dataStart={props.dataStart}
      rowClasses={props.rowClasses}
      cellClasses={props.cellClasses}
      rowHeight={rowH()}
      headerHeight={headerH()}
      groups={props.groups}
      sort={props.sort}
      rowSelectable={props.rowSelectable}
      columnSelectable={props.columnSelectable}
      cellSelectable={props.cellSelectable}
      cellRangeSelectable={props.cellRangeSelectable}
      selectOnModifierPress={props.selectOnModifierPress}
      selection={props.selection}
      loopSelection={props.loopSelection}
      rowHeader={props.rowHeader}
      stripe={props.stripe ?? true}
      resizableColumns={props.resizableColumns}
      movableColumns={props.movableColumns}
      loading={props.loading}
      hasMore={props.hasMore}
      loadMoreThreshold={props.loadMoreThreshold}
      fontFamily={props.monospace ? mono : props.fontFamily}
      fontSize={cellFontSize()}
      scrollbar={props.scrollbar}
      verticalScrollbar={props.verticalScrollbar}
      horizontalScrollbar={props.horizontalScrollbar}
      bounces={props.bounces}
      focusVisibleStyle={focusRing()}
      style={{ height: resolvedHeight(), ...props.style }}
      classes={props.classes}
      styles={mergeStyles(baseStyles(), props.styles)}
      renderCell={resolvedRenderCell()}
      renderHeaderCell={props.renderHeaderCell}
      empty={
        props.empty ?? (
          <Empty
            icon="document"
            title={props.emptyTitle ?? L("No data", "暂无数据")}
            description={props.emptyDescription}
            style={{ paddingVertical: 24 }}
          />
        )
      }
      loadingView={props.loadingView}
      onSelectionChange={props.onSelectionChange}
      onRowPress={props.onRowPress}
      onColumnPress={props.onColumnPress}
      onDoublePress={props.onDoublePress}
      onRowActivate={props.onRowActivate}
      onContextMenu={props.onContextMenu}
      onSortChange={props.onSortChange}
      onColumnResize={props.onColumnResize}
      onColumnMove={props.onColumnMove}
      onVisibleRowsChange={props.onVisibleRowsChange}
      onVisibleColumnsChange={props.onVisibleColumnsChange}
      onLoadMore={props.onLoadMore}
    />
  );
}

export type {
  DataTableAlign,
  DataTableCell,
  DataTableClasses,
  DataTableColumn,
  DataTableColumnGroup,
  DataTableColumnMove,
  DataTableColumnPress,
  DataTableContextMenu,
  DataTableHeaderCell,
  DataTablePress,
  DataTableRange,
  DataTableRef,
  DataTableSelection,
  DataTableSort,
  DataTableSortDirection,
  DataTableStyles,
  DataTableTarget,
};
