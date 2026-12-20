// The popup families' one surface and the motion they come in with.
import type { JSX, MotionSpec, ViewStyle } from "nsh";
import { createMotion, Easing, reduceMotion, View } from "nsh";
import { Icon } from "./icons";
import { colors, spring } from "./theme";
import { corner, duration, menuGlass, space } from "./tokens";

/** The side of its trigger a popup is on. */
export type PopupSide = "top" | "bottom" | "left" | "right";

/**
 * The surface every anchored popup shares (menus, popovers, a select's
 * list): light floating glass (`menuGlass`) at `corner.field` with `4pt` padding.
 */
export const popupSurface = (): ViewStyle => ({ padding: space.xs, ...menuGlass(colors.popover, corner.field) });

/** Where a popup grows from: the edge that faces its trigger. */
const origins: Record<PopupSide, string> = { bottom: "top", top: "bottom", left: "right", right: "left" };

/** Trigger-facing `transformOrigin` for anchored popups and menus. */
export const popupOrigin = (side: PopupSide = "bottom"): string => origins[side];

/**
 * Anchored popup entrance (`popIn`): emerges from its trigger edge using a
 * critically damped Apple spring (`spring.control`, zero overshoot). Under
 * `reduceMotion()`, plays a crisp `160ms` opacity cross-fade instead of motion.
 */
export function popIn(side: PopupSide = "bottom", distance = 4): MotionSpec {
  if (reduceMotion()) {
    return {
      duration: duration.fade,
      easing: Easing.out(Easing.cubic),
      ignoreReduceMotion: true,
      keyframes: { opacity: [0, 1] },
    };
  }
  const away = side === "top" || side === "left" ? distance : -distance;
  const axis = side === "top" || side === "bottom" ? "translateY" : "translateX";
  return {
    spring: spring.control,
    keyframes: { opacity: [0, 1], scale: [0.96, 1], [axis]: [away, 0] },
  };
}

/**
 * Centered dialog / command-palette entrance (`dialogEnter`): rises `+distance -> 0`
 * (`+8pt -> 0pt` default) from `0.96` scale on critically damped `spring.control`.
 * Under `reduceMotion()`, plays a `160ms` (`duration.fade`) cubic-out opacity cross-fade.
 */
export function dialogEnter(distance = 8): MotionSpec {
  if (reduceMotion()) {
    return {
      duration: duration.fade,
      easing: Easing.out(Easing.cubic),
      ignoreReduceMotion: true,
      keyframes: { opacity: [0, 1] },
    };
  }
  return {
    spring: spring.control,
    keyframes: { opacity: [0, 1], scale: [0.96, 1], translateY: [distance, 0] },
  };
}

/**
 * Symmetric centered dialog / command-palette exit (`dialogExit`): settles `0 -> +distance`
 * (`0 -> +6pt` default) and `1 -> 0.96` scale over `150ms` cubic-in, or a pure opacity
 * fade-out under `reduceMotion()`.
 */
export function dialogExit(distance = 6): MotionSpec {
  return {
    duration: 150,
    easing: Easing.in(Easing.cubic),
    ignoreReduceMotion: true,
    keyframes: reduceMotion()
      ? { opacity: [1, 0] }
      : { opacity: [1, 0], scale: [1, 0.96], translateY: [0, distance] },
  };
}

/**
 * A popup's surface that comes in with `popIn` each time it is made: the
 * content of a `Popover`, a `Menu` or a `Submenu`, which make it on every
 * opening. The look is `class` and `style` (the popup's own box keeps
 * none, so the shadow stays in register with the moving panel); `side` is
 * the trigger's side it opens on.
 */
export function PopIn(props: { side?: PopupSide; testID?: string; class?: string; style?: ViewStyle; children: JSX.Element }) {
  const m = createMotion({ enter: popIn(props.side) });
  return (
    <View testID={props.testID} class={props.class} style={[props.style ?? null, { transformOrigin: popupOrigin(props.side), ...m.style }]}>
      {props.children}
    </View>
  );
}

/**
 * A surface that stays made between showings (a `Tooltip`'s bubble): hidden
 * while it is away, `show` plays `popIn` as it comes back. Call `show` from
 * the popup's `onOpen` and `hide` from its `onClose`.
 */
export function createPresence(side: PopupSide = "top") {
  const m = createMotion({ initial: { opacity: 0 } });
  return {
    style: { transformOrigin: popupOrigin(side), ...m.style } satisfies ViewStyle,
    show: () => void m.play(popIn(side, 3)),
    hide: () => {
      m.stop();
      m.opacity.set(0);
    },
  };
}

/**
 * The mark of a checkable menu item, its `indicator`: a check (a setting)
 * or a dot (one choice of a group) in a box before the label, so the labels
 * of a menu stay in line. It shows the value through the indicator part
 * around it, which takes the item's state: give the item
 * `indicatorClass={menuIndicator}` (`group`), and the mark's `group-checked:`
 * classes follow the item. It fades and grows in from 75 % in
 * 150 ms as the item is checked and goes the same way, so moving a group's
 * choice crosses over from one item to the next. Reduced motion shows it at
 * once.
 */
/** The indicator part `MenuMark` goes in: a group its classes follow. */
export const menuIndicator = "group";

export function MenuMark(props: { kind?: "check" | "dot"; tint: string; size?: number }) {
  const size = () => props.size ?? 16;
  return (
    <View
      class="items-center justify-center opacity-0 scale-75 transition duration-150 ease-out motion-reduce:transition-none group-checked:opacity-100 group-checked:scale-100"
      style={{ width: size(), height: size() }}
    >
      {props.kind === "dot" ? (
        <View style={{ width: 6, height: 6, borderRadius: 3, backgroundColor: props.tint }} />
      ) : (
        <Icon name="check" size={size() - 2} weight={2.7} tint={props.tint} />
      )}
    </View>
  );
}
