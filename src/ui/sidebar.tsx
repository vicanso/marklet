/** The sidebar's row: one look for every entry, with its own context menu. */
import type { JSX, ViewProps, ViewStyle } from "nsh";
import { reduceMotion, signal, View } from "nsh";
import { Button as BaseButton, ContextMenu } from "nsh/base";
import { MenuPanel, menuBox, menuEnter } from "./menu";
import { alpha, colors, focusRing, spring, springTiming } from "./theme";
import { corner, duration, fill, press, size } from "./tokens";
import { Tooltip } from "./tooltip";

/**
 * A sidebar row, `size.row` high. `menu` is its context menu: while that is open the row keeps a light fill (`fill.menuOpen`, fainter than selected),
 * so it is clear which row the menu is about.
 */
export function SidebarRow(props: {
  onPress?: () => void;
  selected?: boolean;
  hideSelectedFill?: boolean;
  onLayout?: ViewProps["onLayout"];
  title?: string;
  testID?: string;
  menu?: JSX.Element;
  children: JSX.Element;
}) {
  const menuOpen = signal(false);
  const rowStyle = (): ViewStyle => ({
    minHeight: size.row,
    minWidth: 0,
    overflow: "hidden",
    marginHorizontal: 10,
    marginVertical: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 10,
    borderRadius: corner.item,
    borderCurve: "continuous",
    backgroundColor:
      props.selected && !props.hideSelectedFill
        ? alpha(colors.text, fill.selected)
        : menuOpen()
          ? alpha(colors.text, fill.menuOpen)
          : "transparent",
    transitionProperty: reduceMotion() ? "background-color" : "background-color, transform",
    transitionDuration: duration.press,
    transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.press),
  });
  const row = props.onPress ? (
    <BaseButton
      testID={props.testID}
      selected={props.selected}
      onPress={props.onPress}
      onLayout={props.onLayout}
      accessibilityLabel={props.title}
      hoverStyle={
        props.selected && props.hideSelectedFill
          ? undefined
          : { backgroundColor: alpha(colors.text, fill.hover) }
      }
      activeStyle={reduceMotion() ? { backgroundColor: alpha(colors.text, fill.press) } : { transform: [{ scale: press.row }] }}
      focusVisibleStyle={focusRing()}
      style={rowStyle()}
    >
      {props.children}
    </BaseButton>
  ) : (
    <View
      testID={props.testID}
      onLayout={props.onLayout}
      accessibilityLabel={props.title}
      tooltip={props.title ? <Tooltip label={props.title} placement="right" /> : undefined}
      style={rowStyle()}
    >
      {props.children}
    </View>
  );
  if (!props.menu) return row;
  return (
    <ContextMenu margin={8} popupStyle={menuBox()} popupStartingStyle={menuEnter()} popupEndingStyle={menuEnter()} onOpenChange={({ open }) => menuOpen.set(open)} trigger={row}>
      <MenuPanel>{props.menu}</MenuPanel>
    </ContextMenu>
  );
}
