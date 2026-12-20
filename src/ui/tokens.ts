/**
 * Noop's design tokens: the one place for sizes, the corner-radius ladder, spacing, type and the floating glass.
 * Colors live in `theme.ts` (from `theme.json`); components in `controls.tsx` read only these.
 */
import type { ViewStyle } from "nsh";
import { keymap, platform } from "nsh";
import { getHighContrast, getReduceTransparency } from "../lib/preferences";
import { alpha, colors, isDark } from "./theme";

/** A touch screen: 44-point targets. */
export const touch = !(platform.idiom === "desktop" || platform.idiom === "mac");

/**
 * Sizes: one scale for every control, as gpui-kit's `Size`: a `md` control (a button, an icon button, a field, a
 * number input) is `control` high, a `sm` one `controlSm`, so any of them line up in a row. An icon button is a
 * square of its size's height.
 */
export const size = {
  text: 17,
  line: 26,
  small: 15,
  tiny: 13,
  field: touch ? 44 : 32,
  control: touch ? 44 : 32,
  controlSm: touch ? 36 : 24,
  row: touch ? 44 : 34,
  bar: touch ? 56 : 52,
  sidebar: 264,
  column: 880,
};

/**
 * Type steps (points), each with its line height: a label never sets its own. On a touch screen they follow iOS's
 * Dynamic Type defaults: xs Footnote 13, sm Subheadline 15, md Body 17.
 */
export const font = touch
  ? ({ key: 12, badge: 12, xs: 13, sm: 15, md: 17, lg: 20 } as const)
  : ({ key: 12, badge: 12, xs: 12, sm: 14, md: 16, lg: 17 } as const);
export const leading = touch
  ? ({ key: 16, badge: 16, xs: 18, sm: 20, md: 22, lg: 25 } as const)
  : ({ key: 16, badge: 16, xs: 16, sm: 20, md: 22, lg: 24 } as const);

/**
 * Optical letter-spacing paired by typographic role (`DESIGN.md §4`):
 * negative tracking tightens large headings while captions and count pills
 * open slightly for legibility; body copy stays at `0`.
 */
export const tracking = {
  display: -0.4,
  title: -0.24,
  section: -0.15,
  body: 0,
  meta: 0.05,
  caption: 0.12,
  eyebrow: 0.4,
  count: 0.15,
} as const;

/** What moves with a control's size: its height, side padding, gaps, glyph and type. Shared by every control. */
export const controlMetrics = (sm: boolean) =>
  sm
    ? { height: size.controlSm, padX: 8, gap: 4, icon: 14, font: font.xs, line: leading.xs }
    : { height: size.control, padX: 12, gap: 6, icon: 16, font: font.sm, line: leading.sm };

/**
 * The corner-radius ladder, largest first: the composer, then fields, then buttons and rows, then icon buttons, then
 * badges and keys. Restrained on purpose: a small button never gets a pill.
 */
export const corner = {
  composer: 24,
  /** Round compact control plus its uniform four-point inset. */
  composerCompact: (touch ? 44 : 36) / 2 + 4,
  /** A sheet or an iOS menu: the softest floating surface, as the system's. */
  sheet: 24,
  /** A centered dialog (the settings editors). */
  dialog: 16,
  field: 10,
  control: 8,
  item: 8,
  icon: 6,
  badge: 5,
  key: 4,
} as const;

/** Spacing steps (points). */
export const space = { xs: 4, sm: 6, md: 8, lg: 12, xl: 16, xxl: 24 } as const;


/**
 * The quiet fills of controls, as the text color's opacity over whatever surface they sit on: the same steps in light
 * and dark. `rest` is a secondary control's own fill, `hover` and `press` its states; a ghost control starts clear and
 * takes `hover` / `press`, and the selected or checked one keeps `selected`.
 */
export const fill = { rest: 0.07, hover: 0.12, press: 0.16, ghostHover: 0.1, ghostPress: 0.15, selected: 0.12, menuOpen: 0.06 } as const;

/**
 * A control's edge: a neutral hairline of the text color (`0.11` / `0.18`), stepping up
 * to crisp high-contrast boundaries (`0.28` / `0.42`) when `getHighContrast()` is active.
 */
export const edge = {
  get rest() {
    return getHighContrast() ? 0.28 : 0.11;
  },
  get hover() {
    return getHighContrast() ? 0.42 : 0.18;
  },
};

/** Durations shared by discrete state transitions and reduced-motion cross-fades (milliseconds). */
export const duration = { press: 100, quick: 120, fade: 160, settle: 180, enter: 320 } as const;

/**
 * Press feedback, kept small: pointer-down responds immediately (`press.control`)
 * and releases back on `spring.press`. Rows barely move.
 */
export const press = { control: 0.97, row: 0.985 } as const;

/** Native Apple Liquid Glass availability (iOS 26+ and macOS 26+). */
export const nativeLiquidGlass =
  (platform.os === "ios" || platform.os === "macos") && Number.parseFloat(platform.version) >= 26;

/** iOS 26 and later draw Liquid Glass; earlier iOS falls back to a blur. */
export const iosGlass = platform.os === "ios" && Number.parseFloat(platform.version) >= 26;

const noBackdropBlur = () =>
  platform.os === "linux" || (platform.os === "android" && Number(platform.version) < 31);

/**
 * Heavy structural translucent chrome for persistent navigation (`Sidebar`, `PageBar`):
 * thicker blur and higher opacity than floating overlays so structural regions anchor
 * the window while content scrolls cleanly beneath. Falls back to opaque `tint` when
 * backdrop filtering is unavailable or `opts.opaque` (reduced transparency) is requested.
 */
export const chromeGlass = (tint: string, opts?: { opaque?: boolean }): ViewStyle => {
  const opaque = Boolean(opts?.opaque || getReduceTransparency() || getHighContrast());
  return noBackdropBlur() || opaque
    ? { backgroundColor: tint }
    : {
        backgroundColor: iosGlass ? "transparent" : alpha(tint, isDark() ? 0.84 : 0.8),
        glassEffect: "regular" as const,
        backdropFilter: "blur(24px) saturate(180%)",
      };
};

/** Soft scroll-edge hairline where floating chrome meets scrolling content (`DESIGN.md §2`). */
export const scrollEdgeSep = (scrolled = true): ViewStyle => {
  const hc = getHighContrast();
  return {
    borderBottomWidth: hc ? 1 : 0.5,
    borderBottomColor: scrolled
      ? alpha(colors.text, hc ? (isDark() ? 0.26 : 0.22) : isDark() ? 0.08 : 0.07)
      : "transparent",
  };
};

/**
 * A floating surface, for the composer and cards: Apple's Liquid Glass where it is drawn (iOS 26, macOS 26), a
 * blur elsewhere. Linux, Android before 12, Reduced Transparency, and High Contrast render near-solid `tint`.
 */
export const glass = (
  tint: string,
  cornerRadius: number,
  opts?: { opaque?: boolean },
): ViewStyle => {
  const hc = getHighContrast();
  const opaque = Boolean(opts?.opaque || getReduceTransparency() || hc);
  return {
    borderRadius: cornerRadius,
    borderCurve: "continuous",
    borderWidth: 1,
    borderColor: alpha(colors.text, hc ? 0.28 : 0.1),
    boxShadow: "0 8px 28px rgba(0,0,0,0.1)",
    ...(noBackdropBlur() || opaque
      ? { backgroundColor: tint }
      : {
          backgroundColor: alpha(tint, 0.55),
          glassEffect: "regular" as const,
          backdropFilter: "blur(20px) saturate(180%)",
        }),
  };
};

/** The elevated shadow on the floating page edge when the sidebar is open. */
export const pageShadow: ViewStyle = { boxShadow: "-3px 0 18px rgba(0,0,0,0.08)" };

/**
 * Light floating glass for overlays (`DropdownMenu`, `Popover`, `HoverCard`, `CommandPalette`, `Sheet`, `Toast`).
 * Uses native Liquid Glass on iOS 26+ / macOS 26+ with `blur(20px) saturate(180%)` fallback, specular top edge,
 * and context-scaled elevation shadow (`elevated: true` for large modals/sheets). Falls back to opaque `tint` on
 * Linux, Android < 12, or when Reduced Transparency / High Contrast (`opts.opaque`) is active.
 */
export const menuGlass = (
  tint: string,
  cornerRadius: number,
  opts?: { opaque?: boolean; elevated?: boolean },
): ViewStyle => {
  const hc = getHighContrast();
  const opaque = Boolean(opts?.opaque || getReduceTransparency() || hc);
  const borderProps: ViewStyle = {
    borderRadius: cornerRadius,
    borderCurve: "continuous",
  };
  if (noBackdropBlur() || opaque) {
    return {
      ...borderProps,
      borderWidth: 1,
      borderColor: alpha(colors.text, hc ? (isDark() ? 0.3 : 0.26) : isDark() ? 0.14 : 0.11),
      backgroundColor: tint,
      boxShadow: opts?.elevated
        ? "0 18px 42px -12px rgba(0,0,0,0.28), 0 4px 12px rgba(0,0,0,0.12)"
        : "0 10px 30px -8px rgba(0,0,0,0.18), 0 2px 8px rgba(0,0,0,0.08)",
    };
  }
  if (iosGlass) {
    return {
      ...borderProps,
      borderWidth: 0,
      backgroundColor: "transparent",
      boxShadow: "none",
      glassEffect: "regular" as const,
      backdropFilter: "blur(20px) saturate(180%)",
    };
  }
  const dark = isDark();
  const topHighlight = dark ? "rgba(255,255,255,0.09)" : "rgba(255,255,255,0.85)";
  return {
    ...borderProps,
    borderWidth: 1,
    borderColor: alpha(colors.text, dark ? 0.13 : 0.1),
    backgroundColor: alpha(tint, dark ? 0.84 : 0.88),
    glassEffect: "regular" as const,
    backdropFilter: "blur(20px) saturate(180%)",
    boxShadow: opts?.elevated
      ? `inset 0 1px 0 ${topHighlight}, 0 20px 48px -12px rgba(0,0,0,${dark ? 0.55 : 0.24}), 0 4px 12px rgba(0,0,0,${dark ? 0.35 : 0.1})`
      : `inset 0 1px 0 ${topHighlight}, 0 10px 30px -8px rgba(0,0,0,${dark ? 0.45 : 0.18}), 0 2px 6px rgba(0,0,0,${dark ? 0.25 : 0.08})`,
  };
};

/**
 * The floating surface of a message composer, which the conversation scrolls under. On iOS 26 it is the bare native
 * glass, as `menuGlass`: iOS draws a view's background over its glass (NSH #866), so any fill there veils the
 * material, and the glass draws its own edge, so it takes no hairline or shadow either. Earlier iOS keeps the blur
 * with a light tint; the desktops keep their tinted glass.
 */
export const composerGlass = (active = false): ViewStyle => {
  const hc = getHighContrast();
  const opaque = Boolean(getReduceTransparency() || hc);
  return {
    ...glass(colors.field, corner.composer, { opaque }),
    // Keep the material, fill, border and overflow mask on the same curve.
    // Use the same circular outline for the compact pill and expanded field.
    borderCurve: "circular",
    ...(platform.os === "ios" && !opaque
      ? { backgroundColor: iosGlass ? "transparent" : alpha(colors.field, 0.25) }
      : {}),
    boxShadow: iosGlass && !opaque ? "none" : "0 4px 16px rgba(0,0,0,0.06)",
    borderWidth: (platform.os === "ios" || platform.os === "macos") && !opaque ? 0 : 1,
    borderColor: alpha(colors.text, active ? (hc ? 0.42 : 0.22) : edge.rest),
    transitionProperty: "border-color",
    transitionDuration: duration.quick,
  };
};

/** Canonical Marklet action IDs bound via `keymap.load` so shortcut hints stay live via `keymap.keystrokesFor`. */
export const APP_ACTIONS = {
  toggleSidebar: "marklet::ToggleSidebar",
  togglePanels: "marklet::TogglePanels",
  commandPalette: "marklet::CommandPalette",
  newRun: "marklet::NewRun",
  saveWorkflow: "marklet::SaveWorkflow",
  runWorkflow: "marklet::RunWorkflow",
  navOverview: "marklet::NavOverview",
  navRuns: "marklet::NavRuns",
  navWorkflows: "marklet::NavWorkflows",
  navTools: "marklet::NavTools",
  navSettings: "marklet::NavSettings",
} as const;

/** Resolves a platform-formatted shortcut badge from `keymap.keystrokesFor(action)` with an optional fallback chord. */
export function actionShortcutLabel(action: string, fallbackKeystroke?: string): string {
  const stroke = keymap.keystrokesFor(action)[0] ?? fallbackKeystroke;
  if (!stroke) return "";
  try {
    return keymap.label(stroke);
  } catch {
    return stroke;
  }
}
