// Contrast of pairs that the sheets draw, in all five themes and both modes. The test reads from the sheets which
// token each part uses and from the theme files and scale.css what that token holds; it names no design value.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

const ui = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, ui), 'utf8');
const parts = read('look/parts.css').replace(/\/\*[\s\S]*?\*\//g, '');
const scale = read('look/scale.css');
const themes = readdirSync(new URL('look/themes/', ui)).filter((f) => f.endsWith('.json')).map((f) => [f.slice(0, -5), JSON.parse(read(`look/themes/${f}`))]);

/** Every rule of parts.css as [selector, body], in order, media blocks opened. */
const rules = [...parts.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => [m[1].replace(/^\s*@[^{]*$/, '').trim(), m[2]]);
/** The token in the last declaration of prop in a rule whose selector holds every fragment, or null. */
const tokenOf = (fragments, prop) => {
  let found = null;
  for (const [selector, body] of rules) {
    if (!fragments.every((f) => selector.includes(f))) continue;
    for (const m of body.matchAll(/(?:^|;)\s*([-a-z]+)\s*:\s*([^;]*)/g)) {
      if (m[1] !== prop) continue;
      const name = m[2].match(/var\((--[a-z0-9-]+)/)?.[1];
      if (name) found = name;
    }
  }
  return found;
};
/** What a token holds in one theme and mode: a role of the theme file, else a value of scale.css. */
const valueOf = (name, theme, mode) => {
  const role = name.replace(/^--(?:cf|r)-/, '');
  if (theme[mode][role]) return theme[mode][role];
  const m = scale.match(new RegExp(`${name}:\\s*([^;]+);`));
  assert.ok(m, `${name} is neither a role of the theme files nor a value of scale.css`);
  return m[1].trim();
};
const rgbOf = (colour) => {
  const hex = colour.match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i)?.[1];
  if (hex) return (hex.length === 3 ? [...hex].map((c) => c + c) : hex.match(/../g)).map((h) => parseInt(h, 16));
  const rgb = colour.match(/^rgb\(\s*(\d+)[ ,]+(\d+)[ ,]+(\d+)\s*\)$/);
  assert.ok(rgb, `cannot read the colour ${colour}`);
  return rgb.slice(1).map(Number);
};
const luminance = (colour) => {
  const [r, g, b] = rgbOf(colour).map((v) => { const c = v / 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a, b) => { const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };

/** Pairs as [what, minimum, foreground token, background token]. The fallbacks are the rules that hold when no own rule exists. */
const SOLID = ['[data-cf-bar="solid"]', '.cfc-bar'];
const pairs = () => [
  ['link text in the solid top bar', 4.5,
    tokenOf([...SOLID, ' a'], 'color') ?? tokenOf(['.cfc-page) a'], 'color'), tokenOf(SOLID, 'background')],
  ['focus outline in the solid top bar', 3,
    tokenOf([...SOLID, ':focus-visible'], 'outline-color') ?? tokenOf([':focus-visible'], 'outline'), tokenOf(SOLID, 'background')],
  ['stripe of the Needs you mark on its chip', 3,
    tokenOf(['.cfc-mark[data-state="needs-you"]'], 'background'), tokenOf(['.cfc-chip[data-state="needs-you"]'], 'background')],
];

test('the pairs of the top bar and the Needs you chip have enough contrast in every theme and mode', () => {
  const low = [];
  for (const [what, minimum, fg, bg] of pairs()) {
    assert.ok(fg && bg, `${what}: the sheet names no token for it`);
    for (const [key, theme] of themes) for (const mode of ['light', 'dark']) {
      const ratio = contrast(valueOf(fg, theme, mode), valueOf(bg, theme, mode));
      if (ratio < minimum) low.push(`${key} ${mode}: ${what} ${fg} on ${bg} is ${ratio.toFixed(2)}:1, needs ${minimum}:1`);
    }
  }
  assert.deepEqual(low, []);
});
