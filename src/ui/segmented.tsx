import type { JSX, ViewStyle } from "nsh";
import { platform, Scroll, Text } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { alpha, colors, finish, focusRing } from "./theme";
import { corner, duration, fill, tracking } from "./tokens";

/**
 * Segmented control backed by `nsh/base`'s `Tabs` + `Tab` for native spring
 * indicator transitions and arrow/Home/End keyboard navigation, matching Noop's
 * pill look.
 */
export function Segmented<T extends string>(props: {
  options: readonly { value: T; label: string; count?: number; testID?: string }[];
  value: T;
  onChange: (value: T) => void;
  size?: "small" | "regular";
  fill?: boolean;
  scrollable?: boolean;
  scrollTestID?: string;
  style?: ViewStyle;
  accessibilityLabel?: string;
}) {
  const pointer = platform.idiom === "desktop" || platform.idiom === "mac";
  const spread = !pointer || !!props.fill;
  const horizontalScroll = !!props.scrollable && !spread;
  const inset = 2;
  const height = pointer ? (props.size === "small" ? 26 : 30) : props.size === "small" ? 32 : 36;

  const tabsEl = (
    <Tabs
      orientation="horizontal"
      accessibilityLabel={props.accessibilityLabel}
      indicatorStyle={{
        top: inset,
        bottom: inset,
        borderRadius: pointer ? 7 : 8,
        borderCurve: "continuous",
        backgroundColor: colors.surface,
        borderWidth: 0.5,
        borderColor: alpha(colors.text, 0.08),
      }}
      style={{
        height,
        flexDirection: "row",
        alignItems: "center",
        ...(spread ? { alignSelf: "stretch" as const } : {}),
        ...(horizontalScroll ? { flexShrink: 0 } : props.style),
        padding: inset,
        gap: 2,
        borderRadius: pointer ? 9 : 10,
        borderCurve: "continuous",
        backgroundColor: colors.track,
        borderWidth: 1,
        borderColor: finish.track.borderColor,
      }}
    >
      <Each of={props.options} key={(option) => option.value}>
        {(option) => {
          const selected = () => props.value === option().value;
          return (
            <Tab
              testID={option().testID}
              selected={selected()}
              accessibilityLabel={option().label}
              hitSlop={2}
              onPress={() => {
                if (!selected()) props.onChange(option().value);
              }}
              hoverStyle={!selected() ? { backgroundColor: alpha(colors.text, fill.ghostHover) } : undefined}
              focusVisibleStyle={focusRing()}
              style={{
                ...(spread ? { flex: 1, paddingHorizontal: 8 } : { paddingHorizontal: 10 }),
                alignSelf: "stretch",
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "center",
                gap: 5,
                borderRadius: pointer ? 7 : 8,
                borderCurve: "continuous",
                backgroundColor: "transparent",
                transitionProperty: "background-color",
                transitionDuration: duration.quick,
              }}
            >
              <Text
                style={{
                  numberOfLines: 1,
                  fontSize: pointer ? 12 : props.size === "small" ? 13 : 14,
                  letterSpacing: pointer ? tracking.caption : tracking.body,
                  fontWeight: "500",
                  color: selected() ? colors.text : colors.muted,
                }}
              >
                {option().label}
              </Text>
              <If when={option().count !== undefined}>
                <Text
                  style={{
                    fontSize: pointer ? 11 : 12,
                    letterSpacing: tracking.count,
                    color: colors.faint,
                    fontVariant: ["tabular-nums"],
                  }}
                >
                  {String(option().count)}
                </Text>
              </If>
            </Tab>
          );
        }}
      </Each>
    </Tabs>
  );

  if (horizontalScroll) {
    return (
      <Scroll
        testID={props.scrollTestID}
        horizontal
        scrollbar={false}
        bounces={false}
        fadingEdgeLength={14}
        style={{
          flexShrink: 1,
          minWidth: 0,
          maxWidth: "100%",
          margin: -2,
          ...props.style,
        }}
        contentStyle={{
          flexDirection: "row",
          alignItems: "center",
          padding: 2,
        }}
      >
        {tabsEl}
      </Scroll>
    );
  }

  return tabsEl;
}

/** Compact horizontal tab bar wrapping `nsh/base`'s `Tabs` with native sliding pill indicator and arrow-key navigation. */
export function TabStrip(props: {
  accessibilityLabel?: string;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <Tabs
      orientation="horizontal"
      accessibilityLabel={props.accessibilityLabel}
      indicatorStyle={{
        top: 0,
        bottom: 0,
        borderRadius: corner.control,
        borderCurve: "continuous",
        backgroundColor: alpha(colors.text, fill.selected),
      }}
      style={{
        flex: 1,
        minWidth: 0,
        height: 28,
        overflow: "hidden",
        flexDirection: "row",
        alignItems: "center",
        gap: 4,
        ...props.style,
      }}
    >
      {props.children}
    </Tabs>
  );
}

/** Individual tab item inside `TabStrip`, backed by `nsh/base`'s `Tab`. */
export function TabStripItem(props: {
  selected?: boolean;
  disabled?: boolean;
  onPress?: () => void;
  testID?: string;
  accessibilityLabel?: string;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <Tab
      testID={props.testID}
      selected={props.selected}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel}
      onPress={props.onPress}
      hoverStyle={!props.selected && !props.disabled ? { backgroundColor: alpha(colors.text, fill.ghostHover) } : undefined}
      focusVisibleStyle={focusRing()}
      style={{
        flexShrink: 1,
        minWidth: 0,
        overflow: "hidden",
        height: 28,
        paddingHorizontal: 8,
        borderRadius: corner.control,
        borderCurve: "continuous",
        flexDirection: "row",
        alignItems: "center",
        gap: 5,
        backgroundColor: "transparent",
        transitionProperty: "background-color",
        transitionDuration: duration.quick,
        ...props.style,
      }}
    >
      {props.children}
    </Tab>
  );
}
