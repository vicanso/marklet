import type { JSX, ViewRef, ViewStyle } from "nsh";
import { reduceMotion, signal, View } from "nsh";
import {
  type Align,
  HoverCard as BaseHoverCard,
  type OpenChangeReason,
  type Placement,
  Popover as BasePopover,
} from "nsh/base";
import { popupOrigin, popupSurface } from "./popup";
import { spring, springTiming } from "./theme";
import { duration, space } from "./tokens";

export interface PopoverProps {
  /** Controlled open state; omit for uncontrolled trigger-toggled state. */
  open?: boolean | null;
  defaultOpen?: boolean;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  closeOnEscape?: boolean;
  closeOnPressOutside?: boolean;
  minWidth?: number;
  maxWidth?: number;
  padding?: number;
  anchor?: ViewRef | null;
  trigger: JSX.Element;
  contentStyle?: ViewStyle;
  testID?: string;
  contentTestID?: string;
  accessibilityLabel?: string;
  onOpenChange?: (open: boolean, reason: OpenChangeReason) => void;
  onOpen?: () => void;
  onClose?: () => void;
  onCancel?: () => void;
  children: JSX.Element;
}

export interface HoverCardProps {
  open?: boolean | null;
  defaultOpen?: boolean;
  openDelay?: number;
  closeDelay?: number;
  placement?: Placement;
  align?: Align;
  offset?: number;
  margin?: number;
  minWidth?: number;
  maxWidth?: number;
  padding?: number;
  anchor?: ViewRef | null;
  trigger: JSX.Element;
  contentStyle?: ViewStyle;
  testID?: string;
  contentTestID?: string;
  accessibilityLabel?: string;
  onOpenChange?: (open: boolean, reason: OpenChangeReason) => void;
  onOpen?: () => void;
  onClose?: () => void;
  children: JSX.Element;
}

const popupExitStyle = (side: Placement): ViewStyle => {
  if (reduceMotion()) return { opacity: 0 };
  const away = side === "top" || side === "left" ? 4 : -4;
  const slide = side === "top" || side === "bottom" ? { translateY: away } : { translateX: away };
  return { opacity: 0, filter: "blur(4px)", transform: [{ scale: 0.96 }, slide] };
};

const popupTransitionStyle = (side: Placement): ViewStyle => ({
  transformOrigin: popupOrigin(side),
  filter: "none",
  ...(reduceMotion()
    ? {
        transitionProperty: "opacity",
        transitionDuration: duration.fade,
        transitionTimingFunction: "ease-out",
      }
    : {
        transitionProperty: "opacity, transform, filter",
        transitionTimingFunction: springTiming(spring.control),
      }),
});

/**
 * Anchored popover wrapping `nsh/base`'s `Popover` with `popupSurface()`,
 * symmetric trigger-anchored `spring.control` materialization (`popupStartingStyle` / `popupEndingStyle`),
 * Escape dismissal, and `reduceMotion()` cross-fade.
 */
export function Popover(props: PopoverProps): JSX.Element {
  const resolvedSide = signal<Placement>(props.placement ?? "bottom");

  return (
    <BasePopover
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      open={props.open}
      defaultOpen={props.defaultOpen}
      placement={props.placement ?? "bottom"}
      align={props.align ?? "center"}
      offset={props.offset ?? 6}
      margin={props.margin ?? 8}
      closeOnEscape={props.closeOnEscape ?? true}
      closeOnPressOutside={props.closeOnPressOutside ?? true}
      popupStyle={{
        ...popupSurface(),
        padding: props.padding ?? space.lg,
        minWidth: props.minWidth ?? 220,
        maxWidth: props.maxWidth ?? 380,
        ...props.contentStyle,
        ...popupTransitionStyle(resolvedSide()),
      }}
      popupStartingStyle={popupExitStyle(resolvedSide())}
      popupEndingStyle={popupExitStyle(resolvedSide())}
      onOpenChange={
        props.onOpenChange ? ({ open, reason }) => props.onOpenChange?.(open, reason) : undefined
      }
      onOpen={props.onOpen}
      onClose={props.onClose}
      onCancel={props.onCancel}
      onPosition={({ placement }) => resolvedSide.set(placement)}
      anchor={props.anchor}
      trigger={props.trigger}
    >
      <View testID={props.contentTestID ?? (props.testID ? `${props.testID}-content` : undefined)}>
        {props.children}
      </View>
    </BasePopover>
  );
}

/**
 * Hover/focus preview card wrapping `nsh/base`'s `HoverCard` with the shared
 * `popupSurface()`, symmetric trigger-anchored `spring.control` materialization
 * (`popupStartingStyle` / `popupEndingStyle`), and `reduceMotion()` cross-fade contract.
 */
export function HoverCard(props: HoverCardProps): JSX.Element {
  const resolvedSide = signal<Placement>(props.placement ?? "bottom");

  return (
    <BaseHoverCard
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      open={props.open}
      defaultOpen={props.defaultOpen}
      openDelay={props.openDelay ?? 350}
      closeDelay={props.closeDelay ?? 200}
      placement={props.placement ?? "bottom"}
      align={props.align ?? "center"}
      offset={props.offset ?? 6}
      margin={props.margin ?? 8}
      popupStyle={{
        ...popupSurface(),
        padding: props.padding ?? space.lg,
        minWidth: props.minWidth ?? 220,
        maxWidth: props.maxWidth ?? 360,
        ...props.contentStyle,
        ...popupTransitionStyle(resolvedSide()),
      }}
      popupStartingStyle={popupExitStyle(resolvedSide())}
      popupEndingStyle={popupExitStyle(resolvedSide())}
      onOpenChange={
        props.onOpenChange ? ({ open, reason }) => props.onOpenChange?.(open, reason) : undefined
      }
      onOpen={props.onOpen}
      onClose={props.onClose}
      onPosition={({ placement }) => resolvedSide.set(placement)}
      trigger={props.trigger}
    >
      <View testID={props.contentTestID ?? (props.testID ? `${props.testID}-content` : undefined)}>
        {props.children}
      </View>
    </BaseHoverCard>
  );
}

export type { Align, OpenChangeReason, Placement };
