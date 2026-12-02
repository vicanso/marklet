import { platform, Text, View } from "nsh";
import { alpha, colors, finish } from "./theme";
import { duration, fill } from "./tokens";

/**
 * Segmented control with a raised active pill matching Noop's gallery look.
 * Uses View role="tablist" / role="tab" so pointer clicks and native AppKit
 * titlebar hit-testing stay responsive everywhere.
 */
export function Segmented<T extends string>(props: {
  options: readonly { value: T; label: string; count?: number; testID?: string }[];
  value: T;
  onChange: (value: T) => void;
  size?: "small" | "regular";
  fill?: boolean;
}) {
  const pointer = platform.idiom === "desktop" || platform.idiom === "mac";
  const spread = !pointer || !!props.fill;
  const inset = 2;
  const height = pointer ? (props.size === "small" ? 26 : 30) : props.size === "small" ? 32 : 36;

  return (
    <View
      role="tablist"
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
            <View
              role="tab"
              testID={option().testID}
              accessibilityLabel={option().label}
              accessibilityState={{ selected: selected() }}
              onPress={() => {
                if (!selected()) props.onChange(option().value);
              }}
              hoverStyle={!selected() ? { backgroundColor: alpha(colors.text, fill.ghostHover) } : undefined}
              style={{
                ...(spread ? { flex: 1, paddingHorizontal: 8 } : { paddingHorizontal: 10 }),
                alignSelf: "stretch",
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "center",
                gap: 5,
                borderRadius: pointer ? 7 : 8,
                borderCurve: "continuous",
                backgroundColor: selected() ? colors.surface : "transparent",
                borderWidth: selected() ? 0.5 : 0,
                borderColor: alpha(colors.text, 0.08),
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
            </View>
          );
        }}
      </Each>
    </View>
  );
}
