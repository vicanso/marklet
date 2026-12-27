import { effect, reduceMotion, signal, Text, untracked, View, type JSX, type ViewRef, type ViewStyle } from "nsh";
import {
  Button as BaseButton,
  Collapsible as BaseCollapsible,
  Combobox as BaseCombobox,
  type ComboboxRef,
  type HourCycle,
  Input as BaseInput,
  type MenuPresentation,
  Select as BaseSelect,
  type SelectEntry,
  type SelectItem,
  ShortcutInput as BaseShortcutInput,
  TimeField as BaseTimeField,
  type TimePrecision,
  Toggle as BaseToggle,
  ToggleGroup as BaseToggleGroup,
} from "nsh/base";
import { L } from "../lib/i18n";
import { Icon, type IconName } from "./icons";
import { menuBox, menuEnter } from "./menu";
import { popupSurface } from "./popup";
import { cardEdge } from "./settings";
import { alpha, colors, focusRing, mono, motion, spring, type SpringParams, springTiming, tints } from "./theme";
import { corner, duration, edge, fill, font, press, size, space, touch, tracking } from "./tokens";

export type SelectOption = SelectItem;
export type { ComboboxRef };

/** Animated disclosure region backed by `nsh/base`'s `Collapsible`. */
export function Collapsible(props: {
  open: boolean;
  reveal?: boolean;
  revealSpring?: SpringParams | null;
  content: JSX.Element;
  style?: ViewStyle;
  children?: JSX.Element;
}) {
  return (
    <BaseCollapsible
      open={props.open}
      reveal={props.reveal ?? !reduceMotion()}
      revealSpring={props.revealSpring === undefined ? motion.control : props.revealSpring}
      content={props.content}
      style={props.style}
    >
      {props.children}
    </BaseCollapsible>
  );
}

/** Semantic disclosure trigger wrapping `nsh/base`'s `Button` with `expanded` state. */
export function DisclosureButton(props: {
  expanded: boolean;
  onPress: () => void;
  accessibilityLabel?: string;
  testID?: string;
  hoverStyle?: ViewStyle;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <BaseButton
      testID={props.testID}
      expanded={props.expanded}
      accessibilityLabel={props.accessibilityLabel}
      onPress={() => props.onPress()}
      hoverStyle={props.hoverStyle}
      focusStyle={focusRing()}
      style={props.style}
    >
      {props.children}
    </BaseButton>
  );
}

/**
 * Two-tier Progressive Disclosure container (`DESIGN.md §6`):
 * Starts expanded when `configuredCount > 0` (on initial mount / `resetKey` change) and preserves
 * manual toggle state while the same `resetKey` remains active.
 */
export function AdvancedSection(props: {
  title?: string;
  configuredCount: number;
  defaultExpanded?: boolean;
  resetKey?: string | number;
  testID?: string;
  children: JSX.Element;
}) {
  const expanded = signal<boolean>(props.defaultExpanded ?? props.configuredCount > 0);
  let lastResetKey = props.resetKey;
  let userToggled = false;

  effect(() => {
    const nextKey = props.resetKey;
    if (nextKey !== lastResetKey) {
      lastResetKey = nextKey;
      userToggled = false;
      const count = untracked(() => props.configuredCount);
      expanded.set(props.defaultExpanded ?? count > 0);
      return;
    }
    if (
      !userToggled &&
      props.defaultExpanded === undefined &&
      !untracked(expanded) &&
      props.configuredCount > 0
    ) {
      expanded.set(true);
    }
  });

  const headerText = () => {
    const count = props.configuredCount;
    if (props.title) {
      return count > 0
        ? `${props.title} · ${L(`${count} configured`, `已配置 ${count} 项`)}`
        : props.title;
    }
    return count > 0
      ? L(`Advanced · ${count} configured`, `高级 · 已配置 ${count} 项`)
      : L("Advanced", "高级");
  };

  return (
    <View
      style={{
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: cardEdge(),
        backgroundColor: alpha(colors.text, 0.015),
        overflow: "hidden",
      }}
    >
      <DisclosureButton
        expanded={expanded()}
        testID={props.testID}
        accessibilityLabel={headerText()}
        onPress={() => {
          userToggled = true;
          expanded.update((v) => !v);
        }}
        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 12,
          paddingVertical: 9,
        }}
      >
        <>
          <View
            style={{
              transform: [{ rotate: expanded() ? "90deg" : "0deg" }],
              transitionProperty: reduceMotion() ? "none" : "transform",
              transitionDuration: reduceMotion() ? 0 : duration.settle,
              transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.control),
            }}
          >
            <Icon name="chevron" size={13} tint={colors.faint} />
          </View>
          <Text
            style={{
              flex: 1,
              fontSize: 12.5,
              fontWeight: "600",
              color: props.configuredCount > 0 ? colors.text : colors.muted,
            }}
          >
            {headerText()}
          </Text>
        </>
      </DisclosureButton>
      <Collapsible
        open={expanded()}
        content={
          <View
            style={{
              paddingHorizontal: 12,
              paddingBottom: 12,
              paddingTop: 10,
              borderTopWidth: 1,
              borderTopColor: cardEdge(),
              gap: 12,
            }}
          >
            {props.children}
          </View>
        }
      />
    </View>
  );
}

/** Label + control + optional helper / error slot (wires `accessibilityDescribedBy` when child uses render fn). */
export function Field(props: {
  label: string;
  required?: boolean;
  description?: string;
  error?: string;
  children: JSX.Element | ((describedBy: () => ViewRef | null) => JSX.Element);
}) {
  const needsDescRef = typeof props.children === "function";
  const descRef = needsDescRef ? signal<ViewRef | null>(null) : null;
  const setDescRef = (r: ViewRef) => {
    if (!descRef) return;
    queueMicrotask(() => {
      if (descRef() !== r) descRef.set(r);
    });
  };
  return (
    <View style={{ gap: 6 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 3 }}>
        <Text style={{ fontSize: 13, lineHeight: 18, letterSpacing: tracking.meta, fontWeight: "500", color: colors.text }}>{props.label}</Text>
        <If when={props.required}>
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: colors.danger }}>*</Text>
        </If>
      </View>
      {typeof props.children === "function" ? props.children(descRef!) : props.children}
      <If when={props.error} else={
        <If when={props.description}>
          <Text ref={needsDescRef ? setDescRef : undefined} style={{ fontSize: 12.5, lineHeight: 17, letterSpacing: tracking.caption, color: colors.faint }}>{props.description}</Text>
        </If>
      }>
        <Text ref={needsDescRef ? setDescRef : undefined} style={{ fontSize: 12.5, lineHeight: 17, letterSpacing: tracking.caption, color: colors.danger }}>{props.error}</Text>
      </If>
    </View>
  );
}

/** Multi-line text input in the field look. */
export function Textarea(props: {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  monospace?: boolean;
  minHeight?: number;
  readonly?: boolean;
  testID?: string;
  accessibilityLabel?: string;
  accessibilityDescribedBy?: ViewRef | null;
  style?: ViewStyle;
}) {
  return (
    <BaseInput
      multiline
      testID={props.testID}
      value={props.value}
      placeholder={props.placeholder}
      readonly={props.readonly}
      accessibilityLabel={props.accessibilityLabel ?? props.placeholder}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      class="placeholder:text-faint"
      onChange={({ value }) => props.onChange(value)}
      hoverStyle={{ borderColor: alpha(colors.text, 0.28) }}
      focusStyle={focusRing()}
      style={{
        minHeight: props.minHeight ?? 96,
        paddingHorizontal: space.lg,
        paddingVertical: space.md,
        borderRadius: corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.fieldBorder,
        backgroundColor: colors.field,
        color: colors.text,
        fontFamily: props.monospace ? mono : undefined,
        fontSize: props.monospace ? 13 : font.md,
        transitionProperty: "border-color",
        transitionDuration: duration.quick,
        ...props.style,
      }}
    />
  );
}

/** Estimate desktop popup min-width from option titles so shared-prefix keys remain legible. */
function estimateSelectPopupMinWidth(
  items: SelectItem[],
  minFloor: number,
  maxCap: number,
): number {
  let widest = minFloor;
  for (const item of items) {
    let textW = 0;
    for (const ch of item.title) {
      const cp = ch.codePointAt(0) ?? 0;
      if (cp > 0x7f) {
        textW += 14.5;
      } else if (/[A-Z@#%&WM]/.test(ch)) {
        textW += 10;
      } else {
        textW += 8;
      }
    }
    const rowW = Math.ceil(textW) + 58;
    if (rowW > widest) widest = rowW;
  }
  return Math.min(maxCap, Math.max(minFloor, widest));
}

/** Single-value selector styled as a field with a popover menu list. */
export function SelectField(props: {
  value: string | null;
  items: SelectItem[];
  onChange: (value: string | null) => void;
  placeholder?: string;
  searchable?: boolean;
  searchPlaceholder?: string;
  query?: string;
  onQueryChange?: (query: string) => void;
  disabled?: boolean;
  size?: "sm" | "md";
  align?: "start" | "center" | "end";
  presentation?: MenuPresentation;
  popupMinWidth?: number;
  popupMaxWidth?: number;
  accessibilityLabel?: string;
  accessibilityDescribedBy?: ViewRef | null;
  testID?: string;
  style?: ViewStyle;
}) {
  const sm = () => props.size === "sm";
  const selectedTitle = () => {
    const found = props.items.find((item) => item.value === props.value);
    return found?.title ?? null;
  };
  const popupMinWidth = () => {
    const floor = props.popupMinWidth ?? 180;
    const cap = Math.max(floor, props.popupMaxWidth ?? 420);
    return estimateSelectPopupMinWidth(props.items, floor, cap);
  };
  const popupMaxWidth = () => {
    const floor = props.popupMinWidth ?? 180;
    return Math.max(floor, props.popupMaxWidth ?? 420);
  };

  return (
    <BaseSelect
      testID={props.testID}
      value={props.value}
      items={props.items}
      placeholder={props.placeholder}
      searchable={props.searchable}
      searchPlaceholder={props.searchPlaceholder ?? L("Search…", "搜索…")}
      searchAccessibilityLabel={props.searchPlaceholder ?? L("Search options", "搜索选项")}
      query={props.query}
      onQueryChange={props.onQueryChange ? ({ query }) => props.onQueryChange?.(query) : undefined}
      disabled={props.disabled}
      align={props.align}
      presentation={props.presentation}
      accessibilityLabel={props.accessibilityLabel ?? props.placeholder ?? "Select option"}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      onChange={({ value }) => props.onChange(value)}
      popupStyle={
        touch
          ? menuBox(popupSurface(), "bottom")
          : menuBox(
              { ...popupSurface(), minWidth: popupMinWidth(), maxWidth: popupMaxWidth() },
              "bottom",
            )
      }
      popupStartingStyle={menuEnter("bottom")}
      popupEndingStyle={menuEnter("bottom")}
      searchStyle={{
        color: colors.text,
        fontSize: 13.5,
        paddingHorizontal: space.md,
        height: 34,
        borderBottomWidth: 0.5,
        borderBottomColor: colors.line,
        backgroundColor: "transparent",
      }}
      empty={
        <View style={{ padding: 14, alignItems: "center" }}>
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {L("No matching options", "无匹配选项")}
          </Text>
        </View>
      }
      itemStyle={{ paddingVertical: 1 }}
      renderItem={(entry) => (
        <View
          testID={props.testID ? `${props.testID}-opt-${entry.value}` : undefined}
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
          style={{
            minHeight: touch ? 40 : 30,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: space.md,
            paddingHorizontal: space.md,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            backgroundColor: entry.value === props.value ? alpha(colors.text, fill.rest) : "transparent",
          }}
        >
          <Text style={{ flexGrow: 1, flexShrink: 1, fontSize: 13.5, color: colors.text, numberOfLines: 1 }}>{entry.title}</Text>
          <If when={entry.value === props.value}>
            <Icon name="check" size={14} tint={colors.info} />
          </If>
        </View>
      )}
      trigger={
        <View
          hoverStyle={props.disabled ? undefined : { borderColor: alpha(colors.text, 0.28) }}
          focusStyle={focusRing()}
          style={{
            height: sm() ? size.controlSm : size.field,
            minHeight: sm() ? size.controlSm : size.field,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: space.md,
            paddingHorizontal: sm() ? space.md : space.lg,
            borderRadius: sm() ? corner.control : corner.field,
            borderCurve: "continuous",
            borderWidth: 1,
            borderColor: colors.fieldBorder,
            backgroundColor: colors.field,
            opacity: props.disabled ? 0.45 : 1,
            transitionProperty: "border-color, opacity",
            transitionDuration: duration.quick,
            ...props.style,
          }}
        >
          <Text
            style={{
              flex: 1,
              minWidth: 0,
              numberOfLines: 1,
              fontSize: sm() ? font.xs : font.sm,
              color: selectedTitle() ? colors.text : colors.faint,
            }}
          >
            {selectedTitle() ?? props.placeholder ?? "Select…"}
          </Text>
          <Icon name="chevron-down" size={14} tint={colors.faint} />
        </View>
      }
    />
  );
}

interface ComboboxFieldCommonProps {
  ref?: ComboboxRef | ((ref: ComboboxRef) => void);
  items: SelectItem[];
  placeholder?: string;
  query?: string;
  onQueryChange?: (query: string) => void;
  filterable?: boolean;
  loading?: boolean;
  cleanable?: boolean;
  autoFocus?: boolean;
  disabled?: boolean;
  monospace?: boolean;
  size?: "sm" | "md";
  align?: "start" | "center" | "end";
  presentation?: MenuPresentation;
  popupMinWidth?: number;
  popupMaxWidth?: number;
  subtitles?: Record<string, string>;
  accessibilityLabel?: string;
  accessibilityDescribedBy?: ViewRef | null;
  testID?: string;
  inputTestID?: string;
  style?: ViewStyle;
}

/**
 * Searchable field-styled combobox wrapping `nsh/base`'s `Combobox`.
 * Supports standard item selection and `freeText` mode (preset suggestions + arbitrary custom input).
 */
export function ComboboxField(
  props: ComboboxFieldCommonProps & {
    freeText?: false;
    value: string | null;
    onChange: (value: string | null) => void;
  },
): JSX.Element;
export function ComboboxField(
  props: ComboboxFieldCommonProps & {
    freeText: true;
    value: string;
    onChange: (value: string) => void;
  },
): JSX.Element;
export function ComboboxField(
  props: ComboboxFieldCommonProps & {
    freeText?: boolean;
    value: string | null;
    onChange: ((value: string | null) => void) | ((value: string) => void);
  },
): JSX.Element {
  const sm = () => props.size === "sm";
  const effectiveItems = (): SelectItem[] => {
    const val = (props.value ?? "").trim();
    if (!props.freeText || !val) return props.items;
    if (props.items.some((item) => item.value === val)) return props.items;
    return [...props.items, { value: val, title: val }];
  };
  const popupMinWidth = () => {
    const floor = props.popupMinWidth ?? 200;
    const cap = Math.max(floor, props.popupMaxWidth ?? 440);
    return estimateSelectPopupMinWidth(effectiveItems(), floor, cap);
  };
  const popupMaxWidth = () => {
    const floor = props.popupMinWidth ?? 200;
    return Math.max(floor, props.popupMaxWidth ?? 440);
  };

  return (
    <BaseCombobox
      ref={props.ref}
      testID={props.testID}
      inputTestID={props.inputTestID}
      items={effectiveItems()}
      value={props.value ? [props.value] : []}
      query={props.query}
      filterable={props.filterable}
      loading={props.loading}
      cleanable={props.cleanable}
      autoFocus={props.autoFocus}
      disabled={props.disabled}
      placeholder={props.placeholder}
      align={props.align}
      presentation={props.presentation}
      accessibilityLabel={props.accessibilityLabel ?? props.placeholder ?? L("Combo box", "组合选择框")}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      onChange={({ value }) => {
        const next = value[0] ?? null;
        if (props.freeText) {
          (props.onChange as (v: string) => void)(next ?? "");
        } else {
          (props.onChange as (v: string | null) => void)(next);
        }
      }}
      onQueryChange={({ query }) => {
        props.onQueryChange?.(query);
        if (props.freeText) {
          (props.onChange as (v: string) => void)(query);
        }
      }}
      hoverStyle={props.disabled ? undefined : { borderColor: alpha(colors.text, 0.28) }}
      focusWithinStyle={focusRing()}
      inputClass="placeholder:text-faint"
      inputStyle={{
        flex: 1,
        minWidth: 0,
        alignSelf: "stretch",
        color: colors.text,
        fontFamily: props.monospace ? mono : undefined,
        fontSize: props.monospace ? 13 : sm() ? font.xs : font.md,
        backgroundColor: "transparent",
        borderWidth: 0,
      }}
      clearButtonAccessibilityLabel={L("Clear", "清空")}
      clearButton={
        <View
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.hover) }}
          style={{
            width: 22,
            height: 22,
            borderRadius: 11,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="close" size={12} tint={colors.muted} />
        </View>
      }
      triggerButton={
        <View
          style={{
            width: 24,
            height: 24,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="chevron-down" size={14} tint={colors.faint} />
        </View>
      }
      popupStyle={
        touch
          ? menuBox(popupSurface(), "bottom")
          : menuBox(
              { ...popupSurface(), minWidth: popupMinWidth(), maxWidth: popupMaxWidth() },
              "bottom",
            )
      }
      popupStartingStyle={menuEnter("bottom")}
      popupEndingStyle={menuEnter("bottom")}
      empty={
        <View style={{ padding: 14, alignItems: "center" }}>
          <Text style={{ fontSize: 12.5, color: colors.faint }}>
            {props.freeText
              ? L("Using custom value", "将使用自定义输入值")
              : L("No matching options", "无匹配选项")}
          </Text>
        </View>
      }
      itemStyle={{ paddingVertical: 1 }}
      renderItem={(entry: SelectEntry) => (
        <View
          testID={props.testID ? `${props.testID}-opt-${entry.value}` : undefined}
          hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover) }}
          style={{
            minHeight: touch ? 40 : 30,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: space.md,
            paddingHorizontal: space.md,
            borderRadius: corner.icon,
            borderCurve: "continuous",
            backgroundColor: entry.value === props.value ? alpha(colors.text, fill.rest) : "transparent",
          }}
        >
          <Text
            style={{
              flexGrow: 1,
              flexShrink: 1,
              fontFamily: props.monospace ? mono : undefined,
              fontSize: props.monospace ? 13 : 13.5,
              color: colors.text,
              numberOfLines: 1,
            }}
          >
            {entry.title}
          </Text>
          <If when={Boolean(props.subtitles?.[entry.value])}>
            <Text style={{ fontSize: 11.5, color: colors.faint, flexShrink: 0, numberOfLines: 1 }}>
              {props.subtitles![entry.value]}
            </Text>
          </If>
          <If when={entry.value === props.value}>
            <Icon name="check" size={14} tint={colors.info} />
          </If>
        </View>
      )}
      style={{
        height: sm() ? size.controlSm : size.field,
        minHeight: sm() ? size.controlSm : size.field,
        flexDirection: "row",
        alignItems: "center",
        paddingLeft: sm() ? space.md : space.lg,
        paddingRight: space.xs,
        gap: space.xs,
        borderRadius: sm() ? corner.control : corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.fieldBorder,
        backgroundColor: colors.field,
        opacity: props.disabled ? 0.45 : 1,
        transitionProperty: "border-color, opacity",
        transitionDuration: duration.quick,
        ...props.style,
      }}
    />
  );
}

/** Accessible keyboard-navigable group of `ToggleChip` controls backed by `nsh/base`'s `ToggleGroup`. */
export function ToggleChipGroup(props: {
  axis?: "horizontal" | "vertical";
  disabled?: boolean;
  style?: ViewStyle;
  testID?: string;
  children: JSX.Element;
}) {
  return (
    <BaseToggleGroup
      axis={props.axis}
      disabled={props.disabled}
      testID={props.testID}
      style={{
        flexDirection: "row",
        flexWrap: "wrap",
        alignItems: "center",
        gap: 6,
        ...props.style,
      }}
    >
      {props.children}
    </BaseToggleGroup>
  );
}

/** Pill toggle chip backed by `nsh/base`'s `Toggle` with consistent pressed/hover/focus styling. */
export function ToggleChip(props: {
  pressed: boolean;
  onChange: (pressed: boolean) => void;
  label: string;
  icon?: IconName;
  trailingIcon?: IconName;
  trailingTint?: string;
  showCheck?: boolean;
  tone?: "info" | "accent" | "neutral";
  size?: "xs" | "sm";
  monospace?: boolean;
  disabled?: boolean;
  testID?: string;
  accessibilityLabel?: string;
}) {
  const tone = () => props.tone ?? "info";
  const xs = () => props.size === "xs";
  const activeBg = () => {
    switch (tone()) {
      case "accent":
        return tints.accent;
      case "neutral":
        return alpha(colors.text, fill.selected);
      default:
        return tints.info;
    }
  };
  const activeFg = () => {
    switch (tone()) {
      case "accent":
        return colors.accent;
      case "neutral":
        return colors.text;
      default:
        return colors.info;
    }
  };
  const activeBorder = () => {
    switch (tone()) {
      case "accent":
        return alpha(colors.accent, 0.45);
      case "neutral":
        return alpha(colors.text, 0.22);
      default:
        return alpha(colors.info, 0.5);
    }
  };

  return (
    <BaseToggle
      testID={props.testID}
      pressed={props.pressed}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      onChange={({ pressed }) => props.onChange(pressed)}
      focusStyle={focusRing()}
      hoverStyle={
        props.disabled
          ? undefined
          : {
              backgroundColor: props.pressed
                ? activeBg()
                : alpha(colors.text, xs() ? fill.hover : fill.ghostHover),
            }
      }
      activeStyle={props.disabled || reduceMotion() ? undefined : { transform: [{ scale: press.control }] }}
      style={{
        height: xs() ? 22 : 28,
        paddingHorizontal: xs() ? 8 : 10,
        flexDirection: "row",
        alignItems: "center",
        gap: xs() ? 4 : 5,
        borderRadius: xs() ? corner.badge : corner.control,
        borderCurve: "continuous",
        borderWidth: xs() && !props.pressed ? 0 : 1,
        borderColor: props.pressed ? activeBorder() : colors.border,
        backgroundColor: props.pressed
          ? activeBg()
          : xs()
            ? alpha(colors.text, fill.rest)
            : colors.inset,
        opacity: props.disabled ? 0.45 : 1,
        transitionProperty: reduceMotion() ? "background-color, border-color" : "background-color, border-color, transform",
        transitionDuration: duration.press,
        transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.press),
      }}
    >
      <If when={Boolean(props.showCheck && props.pressed)}>
        <Icon name="check" size={xs() ? 10 : 12} tint={activeFg()} />
      </If>
      <If when={Boolean(props.icon && !(props.showCheck && props.pressed))}>
        <Icon name={props.icon!} size={xs() ? 10 : 12} tint={props.pressed ? activeFg() : colors.muted} />
      </If>
      <Text
        style={{
          fontFamily: props.monospace ? mono : undefined,
          fontSize: xs() ? 11 : 12,
          fontWeight: props.pressed ? "600" : "400",
          color: props.pressed ? activeFg() : xs() ? colors.muted : colors.text,
        }}
      >
        {props.label}
      </Text>
      <If when={Boolean(props.trailingIcon)}>
        <Icon name={props.trailingIcon!} size={xs() ? 10 : 11} tint={props.trailingTint ?? colors.muted} />
      </If>
    </BaseToggle>
  );
}

/** Segmented time-of-day field wrapping `nsh/base`'s `TimeField` with Marklet field tokens. */
export function TimeField(props: {
  value?: string | null;
  defaultValue?: string;
  min?: string | null;
  max?: string | null;
  precision?: TimePrecision;
  hourCycle?: HourCycle;
  disabled?: boolean;
  size?: "sm" | "md";
  testID?: string;
  accessibilityLabel?: string;
  accessibilityDescribedBy?: ViewRef | null;
  onChange?: (value: string) => void;
  style?: ViewStyle;
}) {
  const sm = () => props.size === "sm";
  const textFontSize = () => (sm() ? font.xs : font.sm);

  return (
    <BaseTimeField
      testID={props.testID}
      value={props.value}
      defaultValue={props.defaultValue}
      min={props.min}
      max={props.max}
      precision={props.precision}
      hourCycle={props.hourCycle}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      onChange={props.onChange ? ({ value }) => props.onChange?.(value) : undefined}
      hoverStyle={props.disabled ? undefined : { borderColor: alpha(colors.text, edge.hover) }}
      focusWithinStyle={focusRing()}
      segmentClass="rounded px-1 focus:bg-info/15 focus:text-info"
      segmentStyle={{
        fontFamily: mono,
        fontSize: textFontSize(),
        color: colors.text,
        fontVariant: ["tabular-nums"],
      }}
      separatorStyle={{
        fontFamily: mono,
        fontSize: textFontSize(),
        color: colors.faint,
      }}
      style={{
        height: sm() ? size.controlSm : size.field,
        minHeight: sm() ? size.controlSm : size.field,
        flexDirection: "row",
        alignItems: "center",
        paddingHorizontal: sm() ? space.sm : space.md,
        gap: 2,
        borderRadius: sm() ? corner.control : corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: colors.fieldBorder,
        backgroundColor: colors.field,
        opacity: props.disabled ? 0.45 : 1,
        transitionProperty: "border-color, opacity",
        transitionDuration: duration.quick,
        ...props.style,
      }}
    />
  );
}

/** Interactive keyboard shortcut recorder wrapping `nsh/base`'s `ShortcutInput`. */
export function ShortcutField(props: {
  value?: string | null;
  defaultValue?: string | null;
  onChange?: (value: string) => void;
  onFocus?: () => void;
  onBlur?: () => void;
  placeholder?: string;
  recordingPlaceholder?: string;
  disabled?: boolean;
  invalid?: boolean;
  size?: "sm" | "md";
  accessibilityLabel?: string;
  testID?: string;
  style?: ViewStyle;
}) {
  const sm = () => props.size === "sm";
  const recording = signal(false);

  return (
    <BaseShortcutInput
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? props.placeholder ?? L("Keyboard shortcut", "快捷键")}
      value={props.value}
      defaultValue={props.defaultValue}
      placeholder={
        recording()
          ? (props.recordingPlaceholder ?? L("Press shortcut… (Esc cancels)", "按下快捷键…（Esc 取消）"))
          : (props.placeholder ?? L("Click to record shortcut…", "点击录制快捷键…"))
      }
      disabled={props.disabled}
      onChange={(event) => props.onChange?.(event.value)}
      onFocus={() => {
        recording.set(true);
        props.onFocus?.();
      }}
      onBlur={() => {
        recording.set(false);
        props.onBlur?.();
      }}
      class="text-[13.5px] font-medium text-foreground data-empty:font-normal data-empty:text-faint"
      hoverStyle={
        props.disabled
          ? undefined
          : { borderColor: props.invalid ? colors.danger : alpha(colors.text, edge.hover) }
      }
      focusStyle={
        props.disabled
          ? undefined
          : {
              borderColor: props.invalid ? colors.danger : colors.info,
              backgroundColor: alpha(colors.info, 0.08),
              ...focusRing(),
            }
      }
      focusVisibleStyle={props.disabled ? undefined : focusRing()}
      style={{
        height: sm() ? size.controlSm : size.field,
        minHeight: sm() ? size.controlSm : size.field,
        flexDirection: "row",
        alignItems: "center",
        paddingHorizontal: sm() ? space.md : space.lg,
        borderRadius: sm() ? corner.control : corner.field,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: props.invalid ? colors.danger : colors.fieldBorder,
        backgroundColor: colors.field,
        opacity: props.disabled ? 0.45 : 1,
        transitionProperty: "border-color, background-color, opacity",
        transitionDuration: duration.quick,
        ...props.style,
      }}
    />
  );
}
