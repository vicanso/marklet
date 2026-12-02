import { platform, Text } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { alpha, colors, finish, focusRing } from "./theme";
import { duration, fill } from "./tokens";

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
  accessibilityLabel?: string;
}) {
  const pointer = platform.idiom === "desktop" || platform.idiom === "mac";
  const spread = !pointer || !!props.fill;
  const inset = 2;
  const height = pointer ? (props.size === "small" ? 26 : 30) : props.size === "small" ? 32 : 36;

  return (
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
                  fontWeight: "500",
                  color: selected() ? colors.text : colors.muted,
                }}
              >
                {option().label}
              </Text>
              <If when={option().count !== undefined}>
                <Text style={{ fontSize: pointer ? 11 : 12, color: colors.faint, fontVariant: ["tabular-nums"] }}>
                  {String(option().count)}
                </Text>
              </If>
            </Tab>
          );
        }}
      </Each>
    </Tabs>
  );
}
