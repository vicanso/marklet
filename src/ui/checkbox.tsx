import type { Edges, JSX, ViewRef, ViewStyle } from "nsh";
import { reduceMotion, Text, View } from "nsh";
import { Checkbox as BaseCheckbox } from "nsh/base";
import { Icon } from "./icons";
import { follow } from "./index";
import { alpha, colors, focusRing, motion } from "./theme";
import { corner, duration, edge, font, leading, press, space, touch, tracking } from "./tokens";

export interface CheckboxProps {
  /** Checked state owned by the caller. */
  checked: boolean;
  /** Partial selection state ("mixed") shown with a minus mark. */
  indeterminate?: boolean;
  /** Called with the requested next boolean value on press or Space/Return activation. */
  onCheckedChange?: (checked: boolean) => void;
  /** Optional alias for `onCheckedChange`. */
  onChange?: (checked: boolean) => void;
  /** Primary inline label displayed beside the checkbox indicator. */
  label?: string;
  /** Optional muted secondary description below `label`. */
  description?: string;
  /** Size tier (`sm` for dense lists/tables, `md` default). */
  size?: "sm" | "md";
  disabled?: boolean;
  invalid?: boolean;
  testID?: string;
  accessibilityLabel?: string;
  accessibilityHint?: string;
  accessibilityDescribedBy?: ViewRef | null;
  hitSlop?: number | Partial<Edges>;
  style?: ViewStyle;
  children?: JSX.Element;
}

/**
 * Accessible checkbox control wrapping `nsh/base`'s `Checkbox` with theme tokens,
 * Lucide check/minus glyphs, and reduced-motion-safe spring feedback.
 */
export function Checkbox(props: CheckboxProps): JSX.Element {
  const sm = () => props.size === "sm";
  const active = () => Boolean(props.checked || props.indeterminate);
  const hasLabelSlot = () => Boolean(props.label || props.description) || "children" in props;
  const boxSize = () => (touch ? (sm() ? 18 : 20) : sm() ? 16 : 18);
  const boxCorner = () => (sm() ? corner.badge : corner.icon);
  const glyphSize = () => (sm() ? 11 : 13);
  const labelLine = () => (sm() ? leading.xs : leading.sm);
  const mark = follow(() => (active() ? 1 : 0), motion.control);

  return (
    <BaseCheckbox
      testID={props.testID}
      checked={props.checked}
      indeterminate={props.indeterminate}
      disabled={props.disabled}
      invalid={props.invalid}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      accessibilityHint={props.accessibilityHint}
      accessibilityDescribedBy={props.accessibilityDescribedBy}
      hitSlop={
        props.hitSlop ?? (hasLabelSlot() ? (touch ? 8 : 4) : touch ? 12 : 8)
      }
      onChange={({ checked }) => {
        if (props.disabled) return;
        props.onCheckedChange?.(checked);
        props.onChange?.(checked);
      }}
      hoverStyle={props.disabled ? undefined : { opacity: 0.86 }}
      activeStyle={
        props.disabled
          ? undefined
          : { transform: [{ scale: reduceMotion() ? 1 : press.control }] }
      }
      focusVisibleStyle={focusRing(2)}
      disabledStyle={{ opacity: 0.45 }}
      style={{
        flexDirection: "row",
        alignItems: "flex-start",
        gap: space.md,
        cursor: "default",
        opacity: props.disabled ? 0.45 : 1,
        ...props.style,
      }}
      indicatorStyle={{
        width: boxSize(),
        height: boxSize(),
        marginTop: hasLabelSlot() ? Math.max(0, (labelLine() - boxSize()) / 2) : 0,
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
        borderRadius: boxCorner(),
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: props.invalid
          ? colors.danger
          : active()
            ? colors.accent
            : alpha(colors.text, edge.rest),
        backgroundColor: active()
          ? props.invalid
            ? colors.danger
            : colors.accent
          : colors.field,
        transitionProperty: reduceMotion() ? "none" : "background-color, border-color",
        transitionDuration: reduceMotion() ? 0 : duration.quick,
      }}
      indicator={
        <View
          style={{
            alignItems: "center",
            justifyContent: "center",
            opacity: mark,
            transform: [
              {
                scale: mark.interpolate({
                  inputRange: [0, 1],
                  outputRange: [0.6, 1],
                }),
              },
            ],
          }}
        >
          <Icon
            name={props.indeterminate ? "minus" : "check"}
            size={glyphSize()}
            weight={2.6}
            tint={colors.onAccent}
          />
        </View>
      }
    >
      <If when={hasLabelSlot()}>
        <View style={{ flexShrink: 1, minWidth: 0, gap: 2 }}>
          <If when={Boolean(props.label)}>
            <Text
              style={{
                fontSize: sm() ? font.xs : font.sm,
                lineHeight: labelLine(),
                letterSpacing: sm() ? tracking.caption : tracking.body,
                fontWeight: "500",
                color: props.invalid ? colors.danger : colors.text,
              }}
            >
              {props.label!}
            </Text>
          </If>
          <If when={Boolean(props.description)}>
            <Text
              style={{
                fontSize: font.xs,
                lineHeight: leading.xs,
                letterSpacing: tracking.caption,
                color: colors.muted,
              }}
            >
              {props.description!}
            </Text>
          </If>
          {props.children}
        </View>
      </If>
    </BaseCheckbox>
  );
}
