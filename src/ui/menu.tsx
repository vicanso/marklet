/**
 * Menus: the popup surface, a row and a separator, shared by every `Menu`, `ContextMenu` and `Submenu` in the app.
 * App code passes `menuPopup()` as `popupStyle` and fills it with `MenuRow` / `MenuSep`; it does not restyle them.
 */
import type { JSX, ViewStyle } from "nsh";
import { platform, reduceMotion, Text, View } from "nsh";
import { MenuItem, MenuSeparator } from "nsh/base";
import { Icon, type IconName } from "./icons";
import { popupOrigin, type PopupSide } from "./popup";
import { alpha, colors, spring, springTiming } from "./theme";
import { corner, duration, fill, font, leading, menuGlass, space, touch, tracking } from "./tokens";

/** iOS menus float with the system's rounder corners (`corner.sheet`). */
const ios = platform.os === "ios";

/**
 * Light floating glass popup for menus across all platforms (`menuGlass`), falling
 * back to opaque `popover` only where backdrop filtering is unavailable.
 */
export const menuPopup = (): ViewStyle => ({
  minWidth: ios ? 200 : 160,
  padding: ios ? space.sm : space.xs,
  ...menuGlass(colors.popover, ios ? corner.sheet : corner.field),
});

/** A row's corner inside the popup: concentric with the popup's corner across its padding. */
export const menuRowCorner = ios ? corner.sheet - space.sm : corner.control - 2;

/**
 * The popup box a `Menu` / `ContextMenu` gets (`popupStyle`, which its submenus take too):
 * anchored to its trigger edge via `transformOrigin`, materializing blur + scale on a critically
 * damped `spring.control`, or cross-fading over `160ms` under `reduceMotion()`.
 */
export const menuBox = (look: ViewStyle = menuPopup(), side: PopupSide = "bottom"): ViewStyle => ({
  ...look,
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
 * Symmetric starting/ending frame of a menu's box (`popupStartingStyle` / `popupEndingStyle`):
 * glass materializes from `blur(6px)` + `0.96` scale out of the trigger edge, or pure opacity under `reduceMotion()`.
 */
export const menuEnter = (side: PopupSide = "bottom"): ViewStyle => {
  if (reduceMotion()) return { opacity: 0 };
  const away = side === "top" || side === "left" ? 4 : -4;
  const slide = side === "top" || side === "bottom" ? { translateY: away } : { translateX: away };
  return { opacity: 0, filter: "blur(6px)", transform: [{ scale: 0.96 }, slide] };
};

/** A menu's contents; the surface is the popup box's (`menuBox`). */
export function MenuPanel(props: { style?: ViewStyle; children: JSX.Element }) {
  return <View style={props.style}>{props.children}</View>;
}

/** A row's hover and press: the ghost control's fills. */
export const menuRowHover = (): ViewStyle => ({ backgroundColor: alpha(colors.text, fill.ghostHover) });
const menuRowPress = (): ViewStyle => ({ backgroundColor: alpha(colors.text, fill.ghostPress) });

/** A menu row: an optional icon and a label (`danger` for a destructive one), or `children` for a custom row. */
export function MenuRow(props: {
  label?: string;
  icon?: IconName;
  danger?: boolean;
  disabled?: boolean;
  onSelect: () => void;
  testID?: string;
  children?: JSX.Element;
}) {
  const fg = () => (props.danger ? colors.danger : colors.text);
  return (
    <MenuItem
      testID={props.testID}
      disabled={props.disabled}
      destructive={props.danger}
      onSelect={props.onSelect}
      hoverStyle={menuRowHover()}
      activeStyle={menuRowPress()}
      disabledStyle={{ opacity: 0.45 }}
      style={{
        minHeight: touch ? 44 : 30,
        flexDirection: "row",
        alignItems: "center",
        gap: space.md,
        paddingHorizontal: space.md,
        borderRadius: menuRowCorner,
        borderCurve: "continuous",
        transitionProperty: "background-color",
        transitionDuration: duration.quick,
      }}
    >
      {props.icon ? <Icon name={props.icon} size={15} tint={props.danger ? colors.danger : colors.muted} /> : null}
      {props.label ? <Text style={{ flex: 1, minWidth: 0, numberOfLines: 1, fontSize: font.sm + 1, lineHeight: leading.sm, letterSpacing: tracking.body, color: fg() }}>{props.label}</Text> : null}
      {props.children}
    </MenuItem>
  );
}

/** The line between groups of a menu. */
export function MenuSep() {
  return <MenuSeparator style={{ height: 1, marginVertical: space.xs, marginHorizontal: space.md, backgroundColor: alpha(colors.text, 0.14) }} />;
}
