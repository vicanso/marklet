import type { JSX, ViewRef, ViewStyle } from "nsh";
import { reduceMotion, signal } from "nsh";
import {
  type Align,
  HoverCard as BaseHoverCard,
  type OpenChangeReason,
  type Placement,
  Popover as BasePopover,
} from "nsh/base";
import { PopIn, popupSurface } from "./popup";
import { finish } from "./theme";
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

const popupExitStyle = () =>
  reduceMotion() ? undefined : ({ opacity: 0, transform: [{ scale: 0.96 }] } satisfies ViewStyle);

const popupTransitionStyle = (): ViewStyle => ({
  transitionProperty: reduceMotion() ? "none" : "opacity, transform",
  transitionDuration: reduceMotion() ? 0 : duration.quick,
  transitionTimingFunction: "ease-in",
});

/**
 * Anchored popover wrapping `nsh/base`'s `Popover` with `popupSurface()`,
 * `finish.menu`, `PopIn` (`popIn`), Escape dismissal, and `reduceMotion()` support.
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
      popupStyle={popupTransitionStyle()}
      popupEndingStyle={popupExitStyle()}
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
      <PopIn
        side={resolvedSide()}
        testID={props.contentTestID ?? (props.testID ? `${props.testID}-content` : undefined)}
        style={{
          ...popupSurface(),
          ...finish.menu,
          padding: props.padding ?? space.lg,
          minWidth: props.minWidth ?? 220,
          maxWidth: props.maxWidth ?? 380,
          ...props.contentStyle,
        }}
      >
        {props.children}
      </PopIn>
    </BasePopover>
  );
}

/**
 * Hover/focus preview card wrapping `nsh/base`'s `HoverCard` with the shared
 * `popupSurface()`, `finish.menu`, `PopIn`, and `reduceMotion()` contract.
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
      popupStyle={popupTransitionStyle()}
      popupEndingStyle={popupExitStyle()}
      onOpenChange={
        props.onOpenChange ? ({ open, reason }) => props.onOpenChange?.(open, reason) : undefined
      }
      onOpen={props.onOpen}
      onClose={props.onClose}
      onPosition={({ placement }) => resolvedSide.set(placement)}
      trigger={props.trigger}
    >
      <PopIn
        side={resolvedSide()}
        testID={props.contentTestID ?? (props.testID ? `${props.testID}-content` : undefined)}
        style={{
          ...popupSurface(),
          ...finish.menu,
          padding: props.padding ?? space.lg,
          minWidth: props.minWidth ?? 220,
          maxWidth: props.maxWidth ?? 360,
          ...props.contentStyle,
        }}
      >
        {props.children}
      </PopIn>
    </BaseHoverCard>
  );
}

export type { Align, OpenChangeReason, Placement };
