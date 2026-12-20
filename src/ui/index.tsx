import type { JSX, ViewStyle } from "nsh";
import { cleanup, effect, Text, View } from "nsh";
import { reduceMotion } from "nsh";
import { type AnimatedValue, createAnimatedValue } from "nsh";
import { platform } from "nsh";
import { Button as BaseButton, Progress } from "nsh/base";
import { alpha, colors, finish, focusRing, motion, spring, springTiming, toneColor, type Tone } from "./theme";
import { duration, fill, press, tracking } from "./tokens";

export * from "./theme";
export { Segmented, TabStrip, TabStripItem } from "./segmented";
export * from "./popup";
export * from "./menu";
export * from "./sidebar";
export * from "./settings";

/**
 * Instructions for the device's input: `touch` on phones and tablets,
 * `pointer` on desktops (a mouse, a touchpad, a keyboard).
 */
export const hint = (touch: string, pointer: string) =>
  platform.idiom === "desktop" || platform.idiom === "mac" ? pointer : touch;

/**
 * A pressable that sinks a little under the finger and springs back (the
 * spring runs natively; only press in / out reach JS).
 */
export function Press(props: {
  onPress?: () => void;
  disabled?: boolean;
  /** How far it shrinks (default 0.97). */
  scale?: number;
  style?: ViewStyle;
  role?: "button" | "tab" | "switch" | "link";
  accessibilityLabel?: string;
  accessibilityState?: { selected?: boolean; checked?: boolean; disabled?: boolean };
  hitSlop?: number;
  /** Under the pointer (default: a slight dim, whatever its children
   * draw; when the look is on `style`, pass the look's own hover). */
  hoverStyle?: ViewStyle;
  children: JSX.Element;
}) {
  const s = createAnimatedValue(1);
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={props.disabled ?? props.accessibilityState?.disabled}
      selected={props.accessibilityState?.selected}
      hoverStyle={props.disabled ? undefined : (props.hoverStyle ?? { opacity: 0.86 })}
      activeStyle={props.disabled || !reduceMotion() ? undefined : { opacity: 0.76 }}
      focusVisibleStyle={focusRing()}
      onPressDown={() => {
        if (!reduceMotion()) void s.spring(props.scale ?? 0.97, spring.press);
      }}
      onPressUp={() => {
        if (!reduceMotion()) void s.spring(1, spring.press);
      }}
      role={props.role ?? "button"}
      accessibilityLabel={props.accessibilityLabel}
      accessibilityState={props.accessibilityState}
      hitSlop={props.hitSlop}
      style={[props.style ?? null, { transform: [{ scale: s }], opacity: props.disabled ? 0.4 : 1 }]}
    >
      {props.children}
    </BaseButton>
  );
}

/**
 * Fades and lifts its content in once mounted via `spring.surface` (`12pt` rise); `index` staggers siblings
 * (`40 ms` apart). Under `reduceMotion()`, falls back to a `160ms` opacity cross-fade with zero slide.
 */
export function Appear(props: { index?: number; flex?: boolean; children: JSX.Element }) {
  const t = createAnimatedValue(0);
  const reduced = reduceMotion();
  const delay = Math.min(8, props.index ?? 0) * 40;
  if (reduced) {
    void t.timing(1, { ...motion.enter, delay });
  } else if (delay > 0) {
    const id = setTimeout(() => void t.spring(1, spring.surface), delay);
    cleanup(() => clearTimeout(id));
  } else {
    void t.spring(1, spring.surface);
  }
  return (
    <View
      style={{
        flex: props.flex ? 1 : undefined,
        opacity: t,
        transform: [{ translateY: reduced ? 0 : t.interpolate({ inputRange: [0, 1], outputRange: [12, 0] }) }],
      }}
    >
      {props.children}
    </View>
  );
}

/**
 * An animated value that springs to `target` each time it changes (a
 * control's state: 1 while on, 0 while off), natively: JS only starts each
 * spring. A change mid-way turns it from where it is, with its velocity;
 * with reduced motion it lands at once. For discrete changes only: what
 * the pointer drives (a dragged thumb, a hover's place) is set in the same
 * frame, never sprung toward the pointer.
 */
export function follow(
  target: () => number,
  spring: { stiffness: number; damping: number } = motion.control,
): AnimatedValue {
  const v = createAnimatedValue(target());
  let shown = target();
  effect(() => {
    const next = target();
    if (next === shown) return;
    shown = next;
    if (reduceMotion()) v.set(next);
    else v.spring(next, spring);
  });
  return v;
}

/** A pointer and a keyboard: the compact sizes of desktops. */
const pointer = platform.idiom === "desktop" || platform.idiom === "mac";

/**
 * The page's density: compact with a pointer (desktops), roomier on a touch
 * screen. Section titles, surfaces, rows and their padding take these, so a
 * demo's sections read the same on every page.
 */
export const density = pointer
  ? { title: 13, note: 12, body: 13, row: 36, pad: 14, gap: 12, surface: 10 }
  : { title: 13, note: 13, body: 15, row: 48, pad: 16, gap: 12, surface: 16 };

/**
 * A section's title and what it shows, above its surface: 13 pt semibold on
 * a desktop, 15 on a touch screen, `right` at the trailing
 * edge (a badge, an action).
 */
function SectionHead(props: { title: string; subtitle?: JSX.Element; right?: JSX.Element }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 8, paddingHorizontal: pointer ? 2 : 4 }}>
      <View style={{ flex: 1, gap: 2 }}>
        <Text
          style={
            pointer
              ? { fontSize: density.title, letterSpacing: tracking.meta, fontWeight: "600", color: colors.text }
              : { fontSize: 15, letterSpacing: tracking.section, fontWeight: "600", color: colors.text }
          }
        >
          {props.title}
        </Text>
        <If when={props.subtitle}>
          <Text style={{ fontSize: density.note, color: colors.muted }}>{props.subtitle}</Text>
        </If>
      </View>
      {props.right}
    </View>
  );
}

/** The flat surface a section's content sits on: one hairline edge, no shadow. */
const surface = (): ViewStyle => ({
  backgroundColor: colors.surface,
  borderRadius: density.surface,
  borderCurve: "continuous",
  borderWidth: 1,
  borderColor: colors.border,
  overflow: "hidden",
});

/**
 * A section of a demo: its title and subtitle above, then one flat surface
 * holding the content, padded (or bare with `flush`, for rows and stages that
 * reach its edges).
 */
export function Card(props: {
  title?: string;
  subtitle?: JSX.Element;
  right?: JSX.Element;
  flush?: boolean;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  return (
    <View style={[{ gap: 8 }, props.style ?? null]}>
      <If when={props.title}>
        <SectionHead title={props.title!} subtitle={props.subtitle} right={props.right} />
      </If>
      <View style={surface()}>
        <If when={!props.flush} else={props.children}>
          <Inset>{props.children}</Inset>
        </If>
      </View>
    </View>
  );
}

/**
 * A section's content area: padded and spaced, on the surface it sits on
 * (no surface of its own, so sections never nest boxes).
 */
export function Inset(props: { gap?: number; padding?: number; children: JSX.Element }) {
  return <View style={{ padding: props.padding ?? density.pad, gap: props.gap ?? density.gap }}>{props.children}</View>;
}

/** A row inside an inset, with a hairline above all but the first. */
export function Row(props: { first?: boolean; onPress?: () => void; children: JSX.Element }) {
  return (
    <View
      onPress={props.onPress}
      role={props.onPress ? "button" : undefined}
      hoverStyle={
        props.onPress
          ? { backgroundColor: alpha(colors.text, fill.ghostHover / 2) }
          : undefined
      }
      activeStyle={
        props.onPress
          ? reduceMotion()
            ? { backgroundColor: colors.raised }
            : { backgroundColor: colors.raised, transform: [{ scale: press.row }] }
          : undefined
      }
      focusVisibleStyle={props.onPress ? focusRing() : undefined}
      style={{
        minHeight: density.row,
        paddingVertical: 8,
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        borderTopWidth: props.first ? 0 : 1,
        borderTopColor: colors.line,
        ...(props.onPress
          ? {
              transitionProperty: reduceMotion()
                ? "background-color"
                : "background-color, transform",
              transitionDuration: duration.press,
              transitionTimingFunction: reduceMotion()
                ? "ease-out"
                : springTiming(spring.press),
            }
          : {}),
      }}
    >
      {props.children}
    </View>
  );
}

/** A ring turning with its top arc in `tint`: work going on. */
export function Spinner(props: { size: number; tint: string }) {
  return (
    <View
      style={{
        width: props.size,
        height: props.size,
        borderRadius: props.size / 2,
        borderWidth: Math.max(1.5, props.size / 8),
        borderColor: alpha(props.tint, 0.25),
        borderTopColor: props.tint,
        animationName: "spin",
        animationDuration: 800,
        animationTimingFunction: "linear",
        animationIterationCount: "infinite",
      }}
    />
  );
}

/** A titled section of controls (the demos' sections): `Card`'s look, `note` at its trailing edge. */
export function Section(props: { title: string; note?: string; style?: ViewStyle; children: JSX.Element }) {
  return (
    <Card
      title={props.title}
      right={
        props.note ? (
          <Text style={{ fontSize: density.note, color: colors.faint, fontVariant: ["tabular-nums"] }}>
            {props.note}
          </Text>
        ) : undefined
      }
      style={props.style}
    >
      {props.children}
    </Card>
  );
}

/** A horizontal meter with an optional marker (a limit), backed by `nsh/base`'s `Progress`. */
export function Meter(props: { value: number; tone?: Tone; marker?: number; accessibilityLabel?: string }) {
  const pct = () => Math.max(0, Math.min(1, props.value)) * 100;
  const fillColor = () => (props.tone && props.tone !== "accent" ? toneColor(props.tone) : colors.accentFill);
  return (
    <View style={{ position: "relative" }}>
      <Progress
        value={pct()}
        accessibilityLabel={props.accessibilityLabel}
        trackStyle={{
          height: 6,
          borderRadius: 3,
          backgroundColor: colors.track,
          borderWidth: 1,
          overflow: "hidden",
          ...finish.track,
        }}
        indicatorStyle={{
          height: 4,
          borderRadius: 2,
          backgroundColor: fillColor(),
        }}
      />
      <If when={props.marker !== undefined}>
        <View
          style={{
            position: "absolute",
            left: `${(props.marker ?? 0) * 100}%`,
            top: -3,
            width: 2,
            height: 12,
            borderRadius: 1,
            backgroundColor: colors.text,
          }}
        />
      </If>
    </View>
  );
}

export { Icon, type IconName } from "./icons";
export { Tooltip, TooltipContent } from "./tooltip";
export * from "./tokens";
export * from "./controls";
export * from "./checkbox";
export * from "./data";
export * from "./table";
export * from "./popover";
export * from "./accordion";
export * from "./page";
export * from "./marklet";
