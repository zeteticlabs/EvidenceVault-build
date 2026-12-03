import { describe, expect, it } from "vitest";
import { checkAllLooks, contrastRatio, parseHex } from "./contrast.ts";
import { DEFAULT_LOOK, LOOKS, LOOK_IDS, cssVarName } from "./tokens.ts";

describe("contrast", () => {
  it("matches known WCAG values", () => {
    expect(contrastRatio("#000000", "#FFFFFF")).toBeCloseTo(21, 5);
    expect(contrastRatio("#777777", "#FFFFFF")).toBeCloseTo(4.48, 2);
    expect(parseHex("#abc")).toEqual([170, 187, 204]);
    expect(() => parseHex("blue")).toThrow();
  });

  it("every text pair is at least 4.5:1 and every focus/control pair 3:1 in every look, sidebar included", () => {
    const failures = checkAllLooks().filter((r) => !r.ok);
    expect(failures).toEqual([]);
  });

  it("uses opaque colors only (no alpha)", () => {
    for (const look of Object.values(LOOKS)) {
      for (const v of Object.values(look.colors)) expect(v).toMatch(/^#[0-9A-F]{6}$/i);
      for (const v of Object.values(look.sidebar ?? {})) expect(v).toMatch(/^#[0-9A-F]{6}$/i);
    }
  });

  it("starts new installs on Sky and lists every look once", () => {
    expect(DEFAULT_LOOK).toBe("sky");
    expect(LOOK_IDS[0]).toBe("sky");
    expect(new Set(LOOK_IDS)).toEqual(new Set(Object.keys(LOOKS)));
  });

  it("names CSS variables in kebab case", () => {
    expect(cssVarName("accentWash")).toBe("--accent-wash");
    expect(cssVarName("surface2")).toBe("--surface2");
  });
});

describe("stylesheet variables", () => {
  it("every var() the stylesheet uses is set by applyLook", async () => {
    const { readFileSync } = await import("node:fs");
    const css = readFileSync(new URL("../styles.css", import.meta.url), "utf8");
    const used = new Set([...css.matchAll(/var\((--[a-z0-9-]+)\)/g)].map((m) => m[1]));
    const defined = new Set([
      ...Object.keys(LOOKS.docket.colors).map(cssVarName),
      ...Object.keys(LOOKS.sky.sidebar ?? {}).map((k) => `--sidebar-${cssVarName(k).slice(2)}`),
      "--font-heading",
      "--font-body",
      "--font-mono",
      "--scheme",
    ]);
    expect([...used].filter((v) => v && !defined.has(v))).toEqual([]);
  });
});
