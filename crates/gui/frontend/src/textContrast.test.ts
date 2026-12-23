import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/**
 * Text the reader has to parse is at least 4.5:1 on what it is drawn on
 * (WCAG AA for text this size), in every theme.
 *
 * The third text colour used to be 2.1:1 to 3.2:1, under a comment saying it
 * was for decoration only, and some 200 labels and sentences used it. A
 * comment cannot hold a ratio, so this does.
 */

const css = readFileSync(new URL("./app.css", import.meta.url), "utf8");

type Tokens = Record<string, string>;
type Rgb = [number, number, number];

/** The custom properties of every block opened by exactly `selector`. */
function declared(selector: string): Tokens {
  const out: Tokens = {};
  for (const [, head, body] of css.matchAll(/^(:root[^{]*?)\s*\{([^}]*)\}/gm)) {
    if (head !== selector) continue;
    const plain = body.replace(/\/\*[\s\S]*?\*\//g, "");
    for (const [, name, value] of plain.matchAll(/--([\w-]+):\s*([^;]+);/g)) {
      out[name] = value.trim();
    }
  }
  return out;
}

const dark = declared(":root");
const light = declared(':root[data-theme="light"]');
const strong = declared(':root[data-high-contrast="true"]');
const strongLight = declared(
  ':root[data-theme="light"][data-high-contrast="true"]',
);

// The light theme is as specific as high contrast and comes first, so both
// of its overrides win over it, the narrower one last.
const THEMES: [string, Tokens][] = [
  ["dark", dark],
  ["light", { ...dark, ...light }],
  ["dark, high contrast", { ...dark, ...strong }],
  ["light, high contrast", { ...dark, ...light, ...strong, ...strongLight }],
];

/** Draw a token over what is under it. */
function over(tokens: Tokens, name: string, under: Rgb): Rgb {
  const value = tokens[name];
  const alias = /^var\(--([\w-]+)\)$/.exec(value);
  if (alias) return over(tokens, alias[1], under);
  const hex = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(value);
  if (hex) return hex.slice(1).map((c) => Number.parseInt(c, 16)) as Rgb;
  const rgba = /^rgba\((.+)\)$/.exec(value);
  if (!rgba) throw new Error(`--${name} is not a colour: ${value}`);
  const [r, g, b, a] = rgba[1].split(",").map(Number);
  return [r, g, b].map((c, i) => c * a + under[i] * (1 - a)) as Rgb;
}

function luminance(rgb: Rgb): number {
  const [r, g, b] = rgb.map((c) => {
    const v = c / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: Rgb, b: Rgb): number {
  const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (high + 0.05) / (low + 0.05);
}

const TEXT = ["text-primary", "text-secondary", "text-tertiary"];
const GROUNDS = [
  "bg-app",
  "bg-activity",
  "bg-rail",
  "bg-panel",
  "bg-card",
  "bg-card-hover",
  "bg-elevated",
];
/** What a hovered or chosen row lays over the ground its list is on. */
const ROW_STATES = ["nav-hover", "bg-input", "selection-bg", "accent-dim"];
/** The black laid over a dialog's panel to make its footer. */
const FOOTER_SHADE = 0.18;
const LIST_GROUNDS = ["bg-app", "bg-panel", "bg-card"];

describe.each(THEMES)("text contrast, %s", (_, tokens) => {
  const app = over(tokens, "bg-app", [0, 0, 0]);
  const surfaces: [string, Rgb][] = GROUNDS.map((g) => [
    g,
    over(tokens, g, app),
  ]);
  for (const ground of LIST_GROUNDS) {
    for (const state of ROW_STATES) {
      surfaces.push([
        `${state} on ${ground}`,
        over(tokens, state, over(tokens, ground, app)),
      ]);
    }
  }

  it.each(TEXT)("--%s is at least 4.5:1 everywhere", (name) => {
    const short = surfaces
      .map(([on, rgb]) => ({
        on,
        ratio: contrast(over(tokens, name, rgb), rgb),
      }))
      .filter((s) => s.ratio < 4.5);
    expect(short).toEqual([]);
  });

  // A dialog's footer is shaded, and the third colour is too quiet there.
  it("--text-secondary is at least 4.5:1 on a shaded footer", () => {
    const panel = over(tokens, "bg-panel", app);
    const footer = panel.map((c) => c * (1 - FOOTER_SHADE)) as Rgb;
    expect(
      contrast(over(tokens, "text-secondary", footer), footer),
    ).toBeGreaterThanOrEqual(4.5);
  });

  it("keeps the three text colours in order", () => {
    const [first, second, third] = TEXT.map((name) =>
      contrast(over(tokens, name, app), app),
    );
    expect(first).toBeGreaterThan(second);
    expect(second).toBeGreaterThan(third);
  });
});

it.each([
  ["dark", THEMES[0][1], THEMES[2][1]],
  ["light", THEMES[1][1], THEMES[3][1]],
])("high contrast is higher for the quiet text, %s", (_, normal, high) => {
  const app = over(normal, "bg-app", [0, 0, 0]);
  for (const name of ["text-secondary", "text-tertiary"]) {
    expect(contrast(over(high, name, app), app)).toBeGreaterThan(
      contrast(over(normal, name, app), app),
    );
  }
});
