/** WCAG 2.x contrast math for the token checker and its tests. */
import { LOOKS, LOOK_IDS, SIDEBAR_TEXT_PAIRS, SIDEBAR_UI_PAIRS, TEXT_PAIRS, UI_PAIRS } from "./tokens.ts";
import type { Look } from "../ipc-types.ts";

/** Parses `#RGB` or `#RRGGBB` into 0–255 channels. Throws on anything else. */
export function parseHex(hex: string): [number, number, number] {
  const m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(hex.trim());
  if (!m || m[1] === undefined) throw new Error(`Not a hex color: ${hex}`);
  let h = m[1];
  if (h.length === 3) h = h.replace(/./g, (c) => c + c);
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)) as [number, number, number];
}

/** Relative luminance per WCAG 2.x. */
export function luminance(hex: string): number {
  const [r, g, b] = parseHex(hex).map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Contrast ratio between two colors (1–21). */
export function contrastRatio(a: string, b: string): number {
  const la = luminance(a);
  const lb = luminance(b);
  const [hi, lo] = la > lb ? [la, lb] : [lb, la];
  return (hi + 0.05) / (lo + 0.05);
}

/** One checked pair. */
export interface PairResult {
  look: Look;
  fg: string;
  bg: string;
  ratio: number;
  min: number;
  ok: boolean;
}

/** Checks every text and UI pair in every look. */
export function checkAllLooks(): PairResult[] {
  const out: PairResult[] = [];
  for (const look of LOOK_IDS) {
    const c = LOOKS[look].colors;
    for (const [pairs, min] of [
      [TEXT_PAIRS, 4.5],
      [UI_PAIRS, 3],
    ] as const) {
      for (const [fg, bg] of pairs) {
        const ratio = contrastRatio(c[fg], c[bg]);
        out.push({ look, fg, bg, ratio, min, ok: ratio >= min });
      }
    }
    const sb = LOOKS[look].sidebar;
    if (!sb) continue;
    for (const [pairs, min] of [
      [SIDEBAR_TEXT_PAIRS, 4.5],
      [SIDEBAR_UI_PAIRS, 3],
    ] as const) {
      for (const [fg, bg] of pairs) {
        const ratio = contrastRatio(sb[fg], sb[bg]);
        out.push({ look, fg: `sidebar.${fg}`, bg: `sidebar.${bg}`, ratio, min, ok: ratio >= min });
      }
    }
  }
  return out;
}
