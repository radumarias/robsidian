/// <reference types="node" />
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { applyAppearance } from "./appearance.ts";
import { DEFAULT_PALETTE, PALETTES, PALETTE_IDS, paletteName, parsePalette } from "./palettes.ts";
import { defaultSettings } from "./shell.ts";

// Read from disk: vitest hands back an empty string for a stylesheet imported with ?raw.
const css = readFileSync(resolve(process.cwd(), "src/styles/theme.css"), "utf8");

type Tokens = Record<string, string>;

/** The declarations of the one rule with exactly this selector (outside or inside @media). */
function rule(selector: string): Tokens {
  const start = css.indexOf(`${selector} {`);
  expect(start, `${selector} in theme.css`).toBeGreaterThanOrEqual(0);
  expect(css.indexOf(`${selector} {`, start + 1), `${selector} appears once`).toBe(-1);
  const body = css.slice(css.indexOf("{", start) + 1, css.indexOf("}", start));
  const out: Tokens = {};
  for (const m of body.matchAll(/--([\w-]+):\s*([^;]+);/g)) out[m[1]!] = m[2]!.trim();
  return out;
}

const lightRule = (id: string) => rule(`:root[data-palette="${id}"]`);
const darkRule = (id: string) => rule(`:root[data-palette="${id}"][data-theme="dark"]`);
const darkSystemRule = (id: string) => rule(`  :root[data-palette="${id}"]:not([data-theme="light"])`);

function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi! + 0.05) / (lo! + 0.05);
}

const TOKENS = ["bg-primary", "bg-secondary", "bg-tertiary", "bg-hover", "border", "text", "text-muted", "accent", "accent-soft", "focus"];

describe("palette ids", () => {
  it("parses stored values, defaulting to the default palette", () => {
    for (const id of PALETTE_IDS) expect(parsePalette(id)).toBe(id);
    for (const bad of [undefined, null, "", "Rust", "neon", 1, {}]) expect(parsePalette(bad)).toBe(DEFAULT_PALETTE);
  });

  it("lists each palette once, with a name, default first", () => {
    expect(PALETTES.map((p) => p.id)).toEqual([...PALETTE_IDS]);
    expect(PALETTES[0]?.id).toBe("default");
    expect(new Set(PALETTES.map((p) => p.name)).size).toBe(PALETTES.length);
    expect(paletteName("rust")).toBe("Rust");
  });
});

describe("palettes in theme.css", () => {
  it("leaves the default tokens as the base rules, with no default palette override", () => {
    expect(css).not.toContain('data-palette="default"');
    expect(rule(":root")["accent"]).toBe("#7c5cd6");
    expect(rule(":root[data-theme=\"dark\"]")["accent"]).toBe("#a78bfa");
  });

  for (const p of PALETTES.filter((q) => q.id !== "default")) {
    describe(p.id, () => {
      it("defines every token, light and dark, and the system-dark rule matches the forced-dark rule", () => {
        for (const tokens of [lightRule(p.id), darkRule(p.id)]) for (const t of TOKENS) expect(tokens[t], `${p.id} --${t}`).toBeTruthy();
        expect(darkSystemRule(p.id)).toEqual(darkRule(p.id));
      });

      it("has swatch colours equal to the stylesheet", () => {
        expect(p.swatch.light).toEqual({ bg: lightRule(p.id)["bg-primary"], accent: lightRule(p.id)["accent"] });
        expect(p.swatch.dark).toEqual({ bg: darkRule(p.id)["bg-primary"], accent: darkRule(p.id)["accent"] });
      });

      for (const [mode, tokens] of [["light", lightRule(p.id)], ["dark", darkRule(p.id)]] as const) {
        it(`reads well in ${mode}: text and muted text >= 4.5:1 on every background, accent >= 4.5:1 on the page and sidebar`, () => {
          for (const bg of ["bg-primary", "bg-secondary", "bg-tertiary"]) {
            expect(contrast(tokens["text"]!, tokens[bg]!), `text on ${bg}`).toBeGreaterThanOrEqual(4.5);
            expect(contrast(tokens["text-muted"]!, tokens[bg]!), `muted on ${bg}`).toBeGreaterThanOrEqual(4.5);
          }
          for (const bg of ["bg-primary", "bg-secondary"]) expect(contrast(tokens["accent"]!, tokens[bg]!), `accent on ${bg}`).toBeGreaterThanOrEqual(4.5);
          expect(tokens["focus"]).toBe(tokens["accent"]);
        });
      }
    });
  }
});

describe("applyAppearance", () => {
  it("sets data-theme and data-palette, and clears them for system and default", () => {
    const root = document.createElement("html");
    applyAppearance(root, { theme: "dark", palette: "ocean", fontSize: 17 });
    expect(root.getAttribute("data-theme")).toBe("dark");
    expect(root.getAttribute("data-palette")).toBe("ocean");
    expect(root.style.getPropertyValue("--font-size")).toBe("17px");
    applyAppearance(root, defaultSettings());
    expect(root.hasAttribute("data-theme")).toBe(false);
    expect(root.hasAttribute("data-palette")).toBe(false);
  });
});
