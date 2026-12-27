/** Settings: a titled group of items, each item a row that answers the pointer. */
import type { JSX, ViewStyle } from "nsh";
import { reduceMotion, Text, View } from "nsh";
import { Button as BaseButton, Radio, RadioGroup } from "nsh/base";
import { getHighContrast } from "../lib/preferences";
import { Icon } from "./icons";
import { alpha, colors, focusRing, spring, springTiming } from "./theme";
import { corner, duration, fill, press, tracking } from "./tokens";

/** The settings card's edge and dividers: lighter than `colors.line` by default, stepping up in high-contrast mode. */
export const cardEdge = () => alpha(colors.text, getHighContrast() ? 0.24 : 0.07);

/** A titled group of settings items on one card. */
export function SettingsGroup(props: {
  title: string;
  hint?: string;
  right?: JSX.Element;
  compactTitle?: boolean;
  style?: ViewStyle;
  cardStyle?: ViewStyle;
  testID?: string;
  children: JSX.Element;
}) {
  return (
    <View testID={props.testID} style={{ gap: 8, ...props.style }}>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          paddingHorizontal: props.compactTitle ? 0 : 2,
        }}
      >
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <Text
            style={{
              fontSize: props.compactTitle ? 13 : 15,
              letterSpacing: props.compactTitle ? tracking.caption : tracking.section,
              fontWeight: "600",
              color: props.compactTitle ? colors.muted : colors.text,
            }}
          >
            {props.title}
          </Text>
          {props.hint ? (
            <Text style={{ fontSize: 13.5, lineHeight: 20, letterSpacing: tracking.meta, color: colors.muted }}>
              {props.hint}
            </Text>
          ) : null}
        </View>
        {props.right ?? null}
      </View>
      <View
        style={{
          borderRadius: props.compactTitle ? corner.field : corner.field + 2,
          borderCurve: "continuous",
          borderWidth: 1,
          borderColor: cardEdge(),
          overflow: "hidden",
          ...props.cardStyle,
        }}
      >
        {props.children}
      </View>
    </View>
  );
}

/** One item of a `SettingsGroup`: a hairline above all but the `first`, and a ghost hover fill under the pointer. */
export function SettingsItem(props: {
  first?: boolean;
  compact?: boolean;
  testID?: string;
  style?: ViewStyle;
  onPress?: () => void;
  children: JSX.Element;
}) {
  const sharedStyle: ViewStyle = {
    gap: props.compact ? 10 : 12,
    paddingHorizontal: props.compact ? 14 : 16,
    paddingVertical: props.compact ? 10 : 14,
    borderTopWidth: props.first ? 0 : 1,
    borderTopColor: cardEdge(),
  };

  if (props.onPress) {
    return (
      <BaseButton
        testID={props.testID}
        onPress={props.onPress}
        hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
        activeStyle={
          reduceMotion()
            ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
            : {
                backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                transform: [{ scale: press.row }],
              }
        }
        focusVisibleStyle={focusRing()}
        style={{
          ...sharedStyle,
          cursor: "default",
          transitionProperty: reduceMotion()
            ? "background-color"
            : "background-color, transform",
          transitionDuration: duration.press,
          transitionTimingFunction: reduceMotion()
            ? "ease-out"
            : springTiming(spring.press),
          ...props.style,
        }}
      >
        {props.children}
      </BaseButton>
    );
  }

  return (
    <View testID={props.testID} style={{ ...sharedStyle, ...props.style }}>
      {props.children}
    </View>
  );
}

/** One choice of a `SettingsChoices` group. */
export type SettingsChoice = { id: string; label: string; detail?: string; testID?: string };

/**
 * A group of exclusive choices (a language, a mode) as rows of a `SettingsGroup`: the picked one checked, each row
 * taking the ghost hover fill.
 */
export function SettingsChoices(props: { label: string; choices: SettingsChoice[]; selected: string | null; onPick: (id: string) => void }) {
  return (
    <RadioGroup>
      <Each of={props.choices} key={(c) => c.id}>
        {(c, i) => (
          <Radio
            testID={c().testID}
            checked={c().id === props.selected}
            onChange={() => props.onPick(c().id)}
            accessibilityLabel={c().label}
            hoverStyle={{ backgroundColor: alpha(colors.text, fill.ghostHover / 2) }}
            activeStyle={
              reduceMotion()
                ? { backgroundColor: alpha(colors.text, fill.ghostPress / 2) }
                : {
                    backgroundColor: alpha(colors.text, fill.ghostPress / 2),
                    transform: [{ scale: press.row }],
                  }
            }
            focusVisibleStyle={focusRing()}
            style={{
              minHeight: 48, flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 16, paddingVertical: 10,
              borderTopWidth: i() === 0 ? 0 : 1, borderTopColor: cardEdge(),
              transitionProperty: reduceMotion() ? "background-color" : "background-color, transform",
              transitionDuration: duration.press,
              transitionTimingFunction: reduceMotion() ? "ease-out" : springTiming(spring.press),
            }}
          >
            <View style={{ flex: 1, gap: 2 }}>
              <Text style={{ fontSize: 15, color: colors.text }}>{c().label}</Text>
              <If when={c().detail}>
                <Text style={{ fontSize: 13, color: colors.muted }}>{c().detail}</Text>
              </If>
            </View>
            <View style={{ width: 20, alignItems: "center" }}>
              <If when={c().id === props.selected}>
                <View testID={`choice-check-${c().testID}`}><Icon name="check" size={16} tint={colors.info} /></View>
              </If>
            </View>
          </Radio>
        )}
      </Each>
    </RadioGroup>
  );
}
