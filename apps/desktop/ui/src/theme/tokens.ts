/**
 * Design tokens for the four looks. This file is the single source: the app writes these as
 * CSS custom properties (`--ink`, `--accent`, ...) and `scripts/check-contrast.ts` checks every
 * text pair against WCAG 2.2 (4.5:1 for text, 3:1 for focus rings and control borders).
 *
 * All surfaces are opaque. No translucency, gradients or glass.
 */
import type { Look } from "../ipc-types.ts";

/** One look's colors and fonts. Keys become `--kebab-case` CSS variables. */
export interface LookTokens {
  /** Human name shown in Settings. */
  name: string;
  /** One line describing the look in Settings. */
  blurb: string;
  scheme: "light" | "dark";
  colors: {
    /** Window ground. */
    bg: string;
    /** Panels, inputs, the side panel. */
    surface: string;
    /** Hover, pressed, quiet fills, day headers. */
    surface2: string;
    /** Hairlines (decorative). */
    line: string;
    /** Input and checkbox borders (must be 3:1 on surface). */
    control: string;
    /** Body text. */
    ink: string;
    /** Secondary text. */
    ink2: string;
    /** Meta text (times, counts). Still 4.5:1. */
    ink3: string;
    /** Links and accent text. */
    accent: string;
    /** Primary button fill. */
    accentFill: string;
    /** Label on the primary button. */
    onAccent: string;
    /** Selected row, drop target. */
    accentWash: string;
    /** Focus ring (3:1 on every ground). */
    focus: string;
    positive: string;
    caution: string;
    critical: string;
    criticalFill: string;
    onCritical: string;
    /** Messages sent by the device owner. */
    bubbleMe: string;
    /** Messages from others. */
    bubbleThem: string;
    /** Search-hit highlight behind ink. */
    mark: string;
  };
  /** Optional sidebar colors that differ from the work area (Sky's dark slate sidebar). */
  sidebar?: SidebarTokens;
  fonts: {
    heading: string;
    body: string;
    mono: string;
  };
}

/** Colors the sidebar overrides when a look has its own sidebar. */
export interface SidebarTokens {
  surface: string;
  surface2: string;
  line: string;
  control: string;
  ink: string;
  ink2: string;
  ink3: string;
  accent: string;
  accentWash: string;
  focus: string;
}

const systemSans =
  '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif';
const systemSerif =
  '"Iowan Old Style", "Charter", "Palatino Linotype", "Book Antiqua", Palatino, Georgia, serif';
const systemMono = 'ui-monospace, "SF Mono", Menlo, Consolas, "Cascadia Mono", monospace';

/** The four looks. Sky is the default for new installs. */
export const LOOKS: Record<Look, LookTokens> = {
  sky: {
    name: "Sky",
    blurb: "Calm blue on white, with a light grey sidebar.",
    scheme: "light",
    colors: {
      // iMazing's palette: white pages, light grey (#EDF0F3) quiet fills, deep navy ink and
      // links (#004B84), and its bright sky blue (#319EFF) as the one fill for primary actions,
      // labelled in navy (#071D49) so it reads at 5.8:1. The sky blue stays clear of Brain's
      // royal #2C62E7.
      bg: "#FFFFFF",
      surface: "#FFFFFF",
      surface2: "#EDF0F3",
      line: "#D5DAE0",
      control: "#6C7D8C",
      ink: "#0D151A",
      ink2: "#29343D",
      ink3: "#4F5F6C",
      accent: "#004B84",
      accentFill: "#319EFF",
      onAccent: "#071D49",
      accentWash: "#DDEEFF",
      focus: "#1A86E8",
      positive: "#1B6B34",
      caution: "#7A4F00",
      critical: "#B0251D",
      criticalFill: "#B0251D",
      onCritical: "#FFFFFF",
      // "You" in a warm paper tint, others in cool grey; the blue wash means "selected" only.
      bubbleMe: "#F3EFE7",
      bubbleThem: "#EEF1F4",
      mark: "#F7E08A",
    },
    // The light grey sidebar of the iMazing Mac app. `applyLook` writes these as `--sidebar-*`;
    // styles.css maps them onto `.sidebar` so its children pick them up.
    sidebar: {
      surface: "#EDF0F3",
      surface2: "#E0E5EA",
      line: "#D0D6DD",
      control: "#6A7B8A",
      ink: "#0D151A",
      ink2: "#29343D",
      ink3: "#4A5A67",
      accent: "#004B84",
      accentWash: "#CDE7FF",
      focus: "#1A7AD6",
    },
    fonts: { heading: systemSans, body: systemSans, mono: systemMono },
  },
  docket: {
    name: "Docket",
    blurb: "Ivory paper and green ink, like a legal pad.",
    scheme: "light",
    colors: {
      bg: "#F6F2E6",
      surface: "#FFFDF7",
      surface2: "#ECE6D5",
      line: "#DDD5C0",
      control: "#857D67",
      ink: "#1C201D",
      ink2: "#434A44",
      ink3: "#565D56",
      accent: "#1D5034",
      accentFill: "#1D5034",
      onAccent: "#FFFFFF",
      accentWash: "#DFE9DD",
      focus: "#1D5034",
      positive: "#1C6537",
      caution: "#7A4800",
      critical: "#9E2A22",
      criticalFill: "#9E2A22",
      onCritical: "#FFFFFF",
      bubbleMe: "#E2EBDF",
      bubbleThem: "#FFFDF7",
      mark: "#F2E2A2",
    },
    fonts: { heading: systemSerif, body: systemSans, mono: systemMono },
  },
  chambers: {
    name: "Chambers",
    blurb: "Dark and quiet, easy on the eyes at night.",
    scheme: "dark",
    colors: {
      bg: "#1A1B1D",
      surface: "#222326",
      surface2: "#2C2D31",
      line: "#393A3F",
      control: "#74767E",
      ink: "#E8E9EC",
      ink2: "#B9BDC4",
      ink3: "#A2A6AE",
      accent: "#E5A09B",
      accentFill: "#7A2330",
      onAccent: "#FFFFFF",
      accentWash: "#3A2428",
      focus: "#E5A09B",
      positive: "#86CDA1",
      caution: "#E2B868",
      critical: "#F2958D",
      criticalFill: "#A1302A",
      onCritical: "#FFFFFF",
      bubbleMe: "#382A2D",
      bubbleThem: "#2A2B2F",
      mark: "#6B5418",
    },
    fonts: { heading: systemSans, body: systemSans, mono: systemMono },
  },
  plain: {
    name: "Plain",
    blurb: "Plain grey and black. The least noticeable.",
    scheme: "light",
    colors: {
      bg: "#ECEDEF",
      surface: "#FFFFFF",
      surface2: "#E2E4E7",
      line: "#D2D5D9",
      control: "#7A7F87",
      ink: "#151618",
      ink2: "#42454B",
      ink3: "#55595F",
      accent: "#1A1B1E",
      accentFill: "#1A1B1E",
      onAccent: "#FFFFFF",
      accentWash: "#DADDE1",
      focus: "#1A1B1E",
      positive: "#1C6A3A",
      caution: "#7A5000",
      critical: "#B0251D",
      criticalFill: "#B0251D",
      onCritical: "#FFFFFF",
      bubbleMe: "#D9DCE1",
      bubbleThem: "#FFFFFF",
      mark: "#F4E39C",
    },
    fonts: { heading: systemSans, body: systemSans, mono: systemMono },
  },
};

/** Look ids in the order Settings shows them. */
export const LOOK_IDS: Look[] = ["sky", "docket", "chambers", "plain"];

/** The look new installs start with. */
export const DEFAULT_LOOK: Look = "sky";

/** `accentWash` → `--accent-wash`. */
export function cssVarName(key: string): string {
  return `--${key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`;
}

/** Text tokens and the grounds they appear on; each pair must reach 4.5:1. */
export const TEXT_PAIRS: Array<[keyof LookTokens["colors"], keyof LookTokens["colors"]]> = [
  ...(["ink", "ink2", "ink3"] as const).flatMap((fg) =>
    (["bg", "surface", "surface2", "accentWash", "bubbleMe", "bubbleThem"] as const).map(
      (bg) => [fg, bg] as [keyof LookTokens["colors"], keyof LookTokens["colors"]],
    ),
  ),
  ...(["accent", "positive", "caution", "critical"] as const).flatMap((fg) =>
    (["bg", "surface", "surface2"] as const).map(
      (bg) => [fg, bg] as [keyof LookTokens["colors"], keyof LookTokens["colors"]],
    ),
  ),
  ["accent", "accentWash"],
  // The "For exhibit" mark inside message bubbles.
  ["accent", "bubbleMe"],
  ["accent", "bubbleThem"],
  ["onAccent", "accentFill"],
  ["onCritical", "criticalFill"],
  ["ink", "mark"],
];

/** Sidebar text pairs: ink roles on the sidebar ground, hover and current-page fills. */
export const SIDEBAR_TEXT_PAIRS: Array<[keyof SidebarTokens, keyof SidebarTokens]> = (
  ["ink", "ink2", "ink3", "accent"] as const
).flatMap((fg) => (["surface", "surface2", "accentWash"] as const).map((bg) => [fg, bg] as [keyof SidebarTokens, keyof SidebarTokens]));

/** Sidebar UI pairs: focus ring and current-page bar, control borders. */
export const SIDEBAR_UI_PAIRS: Array<[keyof SidebarTokens, keyof SidebarTokens]> = [
  ["focus", "surface"],
  ["focus", "surface2"],
  ["focus", "accentWash"],
  ["control", "surface"],
];

/** Non-text pairs (focus rings, control borders); each must reach 3:1. */
export const UI_PAIRS: Array<[keyof LookTokens["colors"], keyof LookTokens["colors"]]> = [
  ["focus", "bg"],
  ["focus", "surface"],
  ["focus", "surface2"],
  ["control", "surface"],
  ["control", "bg"],
];
