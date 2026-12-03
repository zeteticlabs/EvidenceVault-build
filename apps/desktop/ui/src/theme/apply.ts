/** Writes a look's tokens onto the document as CSS custom properties (live switch). */
import type { Look } from "../ipc-types.ts";
import { LOOKS, cssVarName, type SidebarTokens } from "./tokens.ts";

const SIDEBAR_KEYS: Array<keyof SidebarTokens> = [
  "surface",
  "surface2",
  "line",
  "control",
  "ink",
  "ink2",
  "ink3",
  "accent",
  "accentWash",
  "focus",
];

/** Applies `look` to `root` (default: `<html>`). */
export function applyLook(look: Look, root: HTMLElement = document.documentElement): void {
  const t = LOOKS[look];
  for (const [k, v] of Object.entries(t.colors)) root.style.setProperty(cssVarName(k), v);
  root.style.setProperty("--font-heading", t.fonts.heading);
  root.style.setProperty("--font-body", t.fonts.body);
  root.style.setProperty("--font-mono", t.fonts.mono);
  root.style.setProperty("--scheme", t.scheme);
  root.style.colorScheme = t.scheme;
  // A look with its own sidebar writes `--sidebar-*`; the others clear any left behind.
  for (const k of SIDEBAR_KEYS) {
    const v = t.sidebar?.[k];
    if (v) root.style.setProperty(`--sidebar-${cssVarName(k).slice(2)}`, v);
    else root.style.removeProperty(`--sidebar-${cssVarName(k).slice(2)}`);
  }
  root.dataset.look = look;
}
