import type { JSX, ViewRef, ViewStyle } from "nsh";
import { context, reduceMotion, signal, Text, View } from "nsh";
import {
  Accordion as BaseAccordion,
  AccordionHeader as BaseAccordionHeader,
  AccordionItem as BaseAccordionItem,
  AccordionPanel as BaseAccordionPanel,
  AccordionTrigger as BaseAccordionTrigger,
} from "nsh/base";
import { Icon, type IconName } from "./icons";
import { cardEdge } from "./settings";
import { alpha, colors, focusRing, motion, spring, springTiming } from "./theme";
import { corner, duration, fill, font, leading, space, touch, tracking } from "./tokens";

interface AccordionCtxValue {
  openValues: () => string[];
  variant: () => "card" | "plain";
  disabled: () => boolean;
  claimFirst: () => boolean;
}

const AccordionCtx = context<AccordionCtxValue>({
  openValues: () => [],
  variant: () => "card",
  disabled: () => false,
  claimFirst: () => false,
});

interface AccordionItemCtxValue {
  value: () => string;
  disabled: () => boolean;
}

const AccordionItemCtx = context<AccordionItemCtxValue>({
  value: () => "",
  disabled: () => false,
});

const AccordionHeaderCtx = context<boolean>(false);

export interface AccordionProps {
  /** Controlled list of open item values. Omit to let the accordion manage `defaultValue`. */
  value?: string[];
  /** Initial open item values when `value` is omitted. */
  defaultValue?: string[];
  /** Allow multiple items to remain open at once. */
  multiple?: boolean;
  disabled?: boolean;
  variant?: "card" | "plain";
  testID?: string;
  accessibilityLabel?: string;
  style?: ViewStyle;
  onValueChange?: (value: string[]) => void;
  onChange?: (value: string[]) => void;
  children?: JSX.Element;
}

export interface AccordionItemProps {
  value: string;
  disabled?: boolean;
  /** Suppresses the top hairline divider in `card` mode (inferred automatically when omitted). */
  first?: boolean;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}

export interface AccordionHeaderProps {
  level?: number;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}

export interface AccordionTriggerProps {
  title?: string;
  subtitle?: string;
  icon?: IconName;
  badge?: JSX.Element;
  trailing?: JSX.Element;
  level?: number;
  chevronPosition?: "leading" | "trailing";
  triggerRef?: (ref: ViewRef) => void;
  testID?: string;
  accessibilityLabel?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}

export interface AccordionPanelProps {
  reveal?: boolean;
  revealSpring?: { stiffness?: number; damping?: number; mass?: number; velocity?: number; frameRate?: number } | null;
  keepMounted?: boolean;
  accessibilityLabel?: string;
  testID?: string;
  style?: ViewStyle;
  children?: JSX.Element;
}

function AccordionChevron(props: { open: boolean }) {
  return (
    <View
      style={{
        flexShrink: 0,
        transform: [{ rotate: props.open ? "90deg" : "0deg" }],
        transitionProperty: reduceMotion() ? "none" : "transform",
        transitionDuration: reduceMotion() ? 0 : duration.settle,
        transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.control),
      }}
    >
      <Icon name="chevron" size={14} tint={colors.muted} />
    </View>
  );
}

/**
 * Stacked expandable sections backed by `nsh/base`'s `Accordion`, styled with
 * `colors.surface`, `cardEdge()`, and critically damped `spring.control` chevron rotation.
 */
export function Accordion(props: AccordionProps): JSX.Element {
  const internal = signal<string[]>(props.defaultValue ?? []);
  let itemCount = 0;
  const openValues = () => (props.value !== undefined ? props.value : internal());
  const variant = () => props.variant ?? "card";

  return (
    <AccordionCtx.Provider
      value={{
        openValues,
        variant,
        disabled: () => Boolean(props.disabled),
        claimFirst: () => itemCount++ === 0,
      }}
    >
      <BaseAccordion
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel}
        value={openValues()}
        multiple={props.multiple}
        disabled={props.disabled}
        onChange={({ value }) => {
          if (props.value === undefined) internal.set(value);
          props.onValueChange?.(value);
          props.onChange?.(value);
        }}
        style={{
          ...(variant() === "card"
            ? {
                borderRadius: corner.field,
                borderCurve: "continuous",
                borderWidth: 1,
                borderColor: cardEdge(),
                backgroundColor: colors.surface,
                overflow: "hidden",
              }
            : { backgroundColor: "transparent" }),
          ...props.style,
        }}
      >
        {props.children}
      </BaseAccordion>
    </AccordionCtx.Provider>
  );
}

export function AccordionItem(props: AccordionItemProps): JSX.Element {
  const acc = AccordionCtx();
  const autoFirst = acc.claimFirst();
  const isFirst = () => (props.first !== undefined ? props.first : autoFirst);

  return (
    <AccordionItemCtx.Provider
      value={{
        value: () => props.value,
        disabled: () => Boolean(props.disabled),
      }}
    >
      <BaseAccordionItem
        testID={props.testID}
        value={props.value}
        disabled={props.disabled}
        style={{
          borderTopWidth: acc.variant() === "card" && !isFirst() ? 1 : 0,
          borderTopColor: cardEdge(),
          backgroundColor: acc.variant() === "card" ? colors.surface : "transparent",
          ...props.style,
        }}
      >
        {props.children}
      </BaseAccordionItem>
    </AccordionItemCtx.Provider>
  );
}

export function AccordionHeader(props: AccordionHeaderProps): JSX.Element {
  return (
    <AccordionHeaderCtx.Provider value={true}>
      <BaseAccordionHeader testID={props.testID} level={props.level ?? 3} style={props.style}>
        {props.children}
      </BaseAccordionHeader>
    </AccordionHeaderCtx.Provider>
  );
}

export function AccordionTrigger(props: AccordionTriggerProps): JSX.Element {
  const acc = AccordionCtx();
  const item = AccordionItemCtx();
  const inHeader = AccordionHeaderCtx();

  const isOpen = () => acc.openValues().includes(item.value());
  const isDisabled = () => acc.disabled() || item.disabled();
  const chevronPos = () => props.chevronPosition ?? "trailing";

  const trigger = (
    <BaseAccordionTrigger
      ref={props.triggerRef}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel ?? props.title}
      hoverStyle={
        isDisabled() ? undefined : { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
      }
      activeStyle={
        isDisabled() ? undefined : { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
      }
      focusVisibleStyle={focusRing(-2)}
      disabledStyle={{ opacity: 0.45 }}
      style={{
        minHeight: touch ? 48 : 42,
        flexDirection: "row",
        alignItems: "center",
        gap: space.md,
        paddingHorizontal: space.xl,
        paddingVertical: space.md,
        cursor: "default",
        transitionProperty: reduceMotion() ? "none" : "background-color",
        transitionDuration: reduceMotion() ? 0 : duration.quick,
        ...props.style,
      }}
    >
      <If when={chevronPos() === "leading"}>
        <AccordionChevron open={isOpen()} />
      </If>
      <If when={Boolean(props.icon)}>
        <Icon name={props.icon!} size={15} tint={colors.muted} />
      </If>
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <If when={props.title !== undefined}>
          <Text
            style={{
              fontSize: touch ? font.md : font.sm,
              lineHeight: touch ? leading.md : leading.sm,
              letterSpacing: tracking.body,
              fontWeight: "600",
              color: colors.text,
            }}
          >
            {props.title!}
          </Text>
        </If>
        <If when={Boolean(props.subtitle)}>
          <Text
            style={{
              fontSize: font.xs,
              lineHeight: leading.xs,
              letterSpacing: tracking.caption,
              color: colors.muted,
            }}
          >
            {props.subtitle!}
          </Text>
        </If>
        {props.children}
      </View>
      {props.badge}
      {props.trailing}
      <If when={chevronPos() === "trailing"}>
        <AccordionChevron open={isOpen()} />
      </If>
    </BaseAccordionTrigger>
  );

  if (inHeader) return trigger;
  return (
    <AccordionHeaderCtx.Provider value={true}>
      <BaseAccordionHeader level={props.level ?? 3}>{trigger}</BaseAccordionHeader>
    </AccordionHeaderCtx.Provider>
  );
}

export function AccordionPanel(props: AccordionPanelProps): JSX.Element {
  return (
    <BaseAccordionPanel
      testID={props.testID}
      reveal={props.reveal ?? !reduceMotion()}
      revealSpring={props.revealSpring ?? motion.control}
      keepMounted={props.keepMounted}
      accessibilityLabel={props.accessibilityLabel}
    >
      <View
        style={{
          paddingHorizontal: space.xl,
          paddingBottom: space.xl,
          paddingTop: space.xs,
          ...props.style,
        }}
      >
        {props.children}
      </View>
    </BaseAccordionPanel>
  );
}
