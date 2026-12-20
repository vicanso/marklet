// Internal design tokens and finishes shared by gallery and website demos.
import type { Tokens, ViewStyle } from "nsh";
import { token } from "nsh";
import { Easing } from "nsh";
import { colorScheme } from "nsh";
import { getHighContrast } from "../lib/preferences";
import finishes from "./finishes.json";

/** Whether the shared example UI shows its dark palette (reactive: reading it subscribes). */
export const isDark = () => colorScheme() !== "light";

/**
 * An object with `dark`'s keys whose getters read `dark` or `light` by the
 * appearance shown, for the finishes below: shadows and gradients are no
 * design tokens, so they stay here while every color is the theme's.
 */
function themed<T extends object>(dark: T, light: T): T {
  const out = {} as T;
  for (const key of Object.keys(dark) as (keyof T)[]) {
    Object.defineProperty(out, key, { enumerable: true, get: () => (isDark() ? dark : light)[key] });
  }
  return out;
}

/** The roles of the palette. */
export interface Palette {
  /** The page behind the cards. */
  background: string;
  /** A card. */
  surface: string;
  /** A surface inside a card. */
  inset: string;
  /** A control on a card (buttons, fields, tracks). */
  raised: string;
  /** An input's well: below the card and the insets it sits on. */
  field: string;
  /** An input's edge. */
  fieldBorder: string;
  border: string;
  /** Hairlines inside insets. */
  line: string;
  text: string;
  muted: string;
  faint: string;
  /** The accent as a foreground: text, icons, lines, small marks. */
  accent: string;
  /** The accent as a fill (buttons, bubbles), with `onAccent` on it. */
  accentFill: string;
  /** Text on the accent fill. */
  onAccent: string;
  /** The main action's button: light on the dark page, dark on the light one. */
  light: string;
  /** Text on `light`. */
  onLight: string;
  /** The app's sidebar, beside the page. */
  sidebar: string;
  /** A floating surface (a tooltip, a menu) and its text. */
  popover: string;
  popoverText: string;
  /** A switch's track when off. */
  track: string;
  /** A switch's knob when off. */
  knob: string;
  /** Code inside insets. */
  code: string;
  info: string;
  warn: string;
  /** Waiting on something (a status dot): yellow, where `warn` is the amber of text. */
  pending: string;
  danger: string;
  up: string;
  switchOn: string;
  down: string;
}

/** An object whose getters read the theme's tokens: reads in a reactive
 * scope (JSX, a `draw`, an effect) follow the appearance and the theme. */
function tokens<K extends string>(names: Record<K, keyof Tokens>): Record<K, string> {
  const out = {} as Record<K, string>;
  for (const key of Object.keys(names) as K[]) {
    Object.defineProperty(out, key, { enumerable: true, get: () => token(names[key]) });
  }
  return out;
}

/**
 * Marklet's semantic palette: a Paper (light) or Graphite (dark) canvas with
 * quiet monochrome neutral ink accent (`brand` `#111111` / `#f5f5f5`),
 * cards and recessed wells, and tabular numerals from `theme.json`.
 */
export const colors: Palette = tokens<keyof Palette>({
  background: "background",
  surface: "card",
  inset: "inset",
  raised: "raised",
  field: "field",
  fieldBorder: "input",
  border: "border",
  line: "line",
  text: "foreground",
  muted: "muted-foreground",
  faint: "faint",
  accent: "brand",
  accentFill: "brand-fill",
  onAccent: "on-brand",
  light: "primary",
  onLight: "primary-foreground",
  sidebar: "sidebar",
  popover: "popover",
  popoverText: "popover-foreground",
  track: "track",
  knob: "knob",
  code: "code",
  info: "info",
  warn: "warn",
  pending: "pending",
  danger: "destructive",
  up: "up",
  switchOn: "switch-on",
  down: "down",
});

/** `color` at opacity `a`. */
export function alpha(color: string, a: number) {
  return `color-mix(in srgb, ${color} ${a * 100}%, transparent)`;
}

/** The charts' series colors, in order (`theme.json`'s `chart-1` to
 * `chart-5`): primary neutral ink first, then stepped slate tones so one
 * series leads and the rest stay quiet. */
export const chart = tokens({
  s1: "chart-1",
  s2: "chart-2",
  s3: "chart-3",
  s4: "chart-4",
  s5: "chart-5",
});

/** Translucent tints of the tones, for fills behind text. */
export const tints = tokens({
  accent: "brand-tint",
  info: "info-tint",
  warn: "warn-tint",
  danger: "destructive-tint",
  up: "up-tint",
  down: "down-tint",
});

/** A surface's finish: a gradient over its color and its shadows. */
export interface Finish {
  backgroundColor?: string;
  backgroundImage?: string;
  boxShadow: string;
  borderColor?: string;
  backdropFilter?: string;
}

/**
 * Light and depth, kept quiet: one-color edges (corners join cleanly), a
 * hard 1-point drop under what stands up and a 1-point inner shade in what
 * is sunk; only floating surfaces (menus, glass) cast a soft
 * shadow. `hover` and `pressed` are a raised control's states, `fill` a
 * slider's or a meter's run of the accent.
 */
export const finish = themed<
  Record<"card" | "inset" | "field" | "raised" | "hover" | "pressed" | "light" | "accent" | "track" | "fill" | "knob" | "pill" | "chip" | "glass" | "menu", Finish>
>(finishes.dark, finishes.light);

export type Tone = "neutral" | "accent" | "info" | "warn" | "danger" | "up" | "down";

/** The color of a tone. */
export const toneColor = (tone: Tone) => (tone === "neutral" ? colors.muted : colors[tone]);
/** The tint of a tone. */
export const toneTint = (tone: Tone) => (tone === "neutral" ? colors.raised : tints[tone]);

/** The monospaced family, for code (API names, identifiers). Figures use
 * the system font with tabular numbers instead. */
export const mono = "monospace";
/** Corner radii (`theme.json`'s `radius-card`, `radius`, `radius-control`). */
export const radius = {
  get card() {
    return token("radius-card");
  },
  get inset() {
    return token("radius");
  },
  get control() {
    return token("radius-control");
  },
};

/** The system header's colors on every page (iOS, Android). */
export const header = {
  get headerStyle() {
    return { backgroundColor: colors.background, color: colors.text, tintColor: colors.accent };
  },
};


/** Unit-mass spring parameters accepted by NSH `Animated.spring` and `MotionSpec.spring`. */
export interface SpringParams {
  stiffness: number;
  damping: number;
}

/**
 * Converts Apple's two-parameter spring `(dampingRatio, responseSeconds)` into
 * NSH unit-mass `(stiffness, damping)` constants (`ω₀ = 2π/T`, `stiffness = ω₀²`,
 * `damping = 2 · ζ · ω₀`). `dampingRatio = 1.0` gives a critically damped spring
 * with zero overshoot.
 */
export function springSpec(dampingRatio: number, responseSeconds: number): SpringParams {
  const omega = (2 * Math.PI) / Math.max(0.05, responseSeconds);
  return {
    stiffness: Math.round(omega * omega),
    damping: Math.round(2 * dampingRatio * omega),
  };
}

/** Formats a spring spec as an NSH `transitionTimingFunction` CSS string. */
export const springTiming = (s: SpringParams): `spring(${string})` =>
  `spring(${s.stiffness}, ${s.damping})`;

/**
 * Apple's exponential-decay momentum projection (`Designing Fluid Interfaces`):
 * projects where velocity (px/s) would naturally decelerate (`d ≈ 0.998`), so
 * snap-point decisions commit to where the gesture is *going*.
 */
export function projectMomentum(velocity: number, decelerationRate = 0.998): number {
  return ((velocity / 1000) * decelerationRate) / (1 - decelerationRate);
}

/**
 * Progressive boundary resistance (`constant = 0.55`): smoothly compresses
 * overshoots against `dimension` instead of hitting a hard stop.
 */
export function rubberband(overshoot: number, dimension: number, constant = 0.55): number {
  if (dimension <= 0) return 0;
  return (overshoot * dimension * constant) / (dimension + constant * Math.abs(overshoot));
}

/**
 * Normative Apple spring presets (`DESIGN.md §5.3`):
 * - `press`    (ζ=1.0,  T=0.16s): instant press settle, no bounce
 * - `control`  (ζ=1.0,  T=0.25s): critically damped UI default (popups, dialogs, accordions, checkboxes)
 * - `surface`  (ζ=1.0,  T=0.35s): layout collapse, panels, entrance settles
 * - `momentum` (ζ=0.82, T=0.32s): slight bounce reserved exclusively for momentum/thumb interactions
 */
export const spring = {
  press: { stiffness: 1542, damping: 78 },
  control: { stiffness: 632, damping: 50 },
  surface: { stiffness: 322, damping: 36 },
  momentum: { stiffness: 386, damping: 32 },
} as const satisfies Record<"press" | "control" | "surface" | "momentum", SpringParams>;

/**
 * Shared motion tokens keeping compatibility aliases mapped onto Apple springs.
 * `enter` provides a crisp 160ms easing curve for `reduceMotion()` cross-fades.
 */
export const motion = {
  press: spring.press,
  settle: spring.surface,
  control: spring.control,
  move: spring.momentum,
  enter: { duration: 160, easing: Easing.out(Easing.cubic) },
} as const;

/**
 * A pressable under the pointer (`hoverStyle`): a whisper of the text color
 * over its surface, quieter than pressed and than selected. Leave it off a
 * disabled control and off a selected one, whose own fill shows.
 */
export const hovered = (): ViewStyle => ({ backgroundColor: alpha(colors.text, 0.1) });

/**
 * The keyboard focus (`focusStyle`): the edge turns the theme's `ring`
 * and a 3-point halo lies around the view (`offset` moves the halo out
 * from the edge), stepping up contrast when `getHighContrast()` is active.
 */
export const focusRing = (offset = 0): ViewStyle => {
  const hc = getHighContrast();
  return {
    borderColor: token("ring"),
    outlineStyle: "solid",
    outlineWidth: 3,
    outlineColor: isDark()
      ? hc
        ? "rgba(245,245,245,0.28)"
        : "rgba(245,245,245,0.12)"
      : hc
        ? "rgba(17,17,17,0.24)"
        : "rgba(17,17,17,0.10)",
    outlineOffset: offset,
  };
};

