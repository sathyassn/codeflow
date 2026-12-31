// Rules that hold for the source of the parts and for their sheet. These tests read files and need no build.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

const ui = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, ui), 'utf8');
const sourceFiles = readdirSync(new URL('parts/src/', ui)).filter((f) => /\.tsx?$/.test(f));
const sheet = read('look/parts.css') + read('look/icons.css') + read('parts/parts.css');

test('every file of the look equals its checksum in the manifest', () => {
  const { files } = JSON.parse(read('look/MANIFEST.json'));
  for (const [path, sum] of Object.entries(files)) {
    const bytes = readFileSync(new URL(`look/${path}`, ui));
    assert.equal(createHash('sha256').update(bytes).digest('hex'), sum, path);
  }
});

const sha = (path) => createHash('sha256').update(readFileSync(new URL(path, ui))).digest('hex');
/** Every file below a folder of the package, as a path from ui/. Folders that start with a dot are left out. */
const filesBelow = (folder) => readdirSync(new URL(`${folder}/`, ui), { withFileTypes: true })
  .filter((e) => !e.name.startsWith('.'))
  .flatMap((e) => (e.isDirectory() ? filesBelow(`${folder}/${e.name}`) : [`${folder}/${e.name}`]));

test('the list of the package covers every file that a consumer copies, and names one version', () => {
  const list = JSON.parse(read('MANIFEST.json'));
  assert.equal(list.version, JSON.parse(read('package.json')).version);
  const copied = [...filesBelow('look'), ...filesBelow('board'), ...filesBelow('parts/src'), 'parts/parts.css', 'package.json', 'tsconfig.json'].sort();
  assert.deepEqual(Object.keys(list.files).sort(), copied);
  for (const [path, sum] of Object.entries(list.files)) assert.equal(sha(path), sum, path);
});

test('the list of the package covers states.json, which the list of the look leaves out', () => {
  const outer = JSON.parse(read('MANIFEST.json')).files, inner = JSON.parse(read('look/MANIFEST.json')).files;
  assert.equal(outer['look/states.json'], sha('look/states.json'));
  // When the look lists the file itself, this line fails and the entry in look-faults can go.
  assert.equal('states.json' in inner, false);
});

test('text that is not ours breaks inside a long word', () => {
  const rules = read('parts/parts.css').replace(/\/\*[\s\S]*?\*\//g, '');
  const ruleOf = (selector) => rules.split('}').find((r) => r.split('{')[0].trim() === selector) ?? '';
  assert.match(ruleOf('.cfc-reported > p'), /overflow-wrap: anywhere/);
  assert.match(ruleOf('.cfc-reported'), /min-width: 0/);
  assert.match(ruleOf(':is(.cfc-st, .cfc-chip, .cfc-entry) > small, .cfc-left-out > .cfc-item'), /overflow-wrap: anywhere/);
});

test('the look holds exactly the five public themes', () => {
  const keys = readdirSync(new URL('look/themes/', ui)).map((f) => f.replace(/\.json$/, '')).sort();
  assert.deepEqual(keys, ['almanac', 'clear', 'console', 'ember', 'mulberry']);
  const inSheet = [...new Set([...read('look/themes.css').matchAll(/data-cf-look="([a-z-]+)"/g)].map((m) => m[1]))].sort();
  assert.deepEqual(inSheet, keys);
});

test('every cfc- class that a part uses has a rule in a sheet', () => {
  const used = new Set();
  for (const file of sourceFiles) for (const m of read(`parts/src/${file}`).matchAll(/cfc-[a-z0-9-]+/g)) used.add(m[0]);
  assert.ok(used.size > 20);
  // These carry no style of their own: they only mark a place for a test or for a rule of the parent.
  const bare = new Set(['cfc-filters', 'cfc-delivery-m']);
  for (const name of used) {
    if (bare.has(name) && !sheet.includes(`.${name}`)) continue;
    assert.ok(new RegExp(`\\.${name}(?![a-z0-9-])`).test(sheet), `no rule for .${name}`);
  }
});

test('a part holds no literal colour and no size in pixels', () => {
  for (const file of sourceFiles) {
    const text = read(`parts/src/${file}`);
    assert.doesNotMatch(text, /#[0-9a-fA-F]{3,8}\b(?![\w-])|rgba?\(|hsla?\(|oklch\(/, `${file}: a literal colour`);
    assert.doesNotMatch(text, /\d+px\b/, `${file}: a size in pixels`);
  }
});

test('a part uses no Tailwind class and imports nothing above its layer', () => {
  for (const file of sourceFiles) {
    const text = read(`parts/src/${file}`);
    for (const m of text.matchAll(/className="([^"]*)"/g)) {
      for (const name of m[1].split(/\s+/).filter(Boolean)) assert.match(name, /^cfc-[a-z0-9-]+$/, `${file}: ${name} is no cfc- class`);
    }
    assert.doesNotMatch(text, /['" ](?:flex|grid|hidden|p[xytblr]?-\d|m[xytblr]?-\d|gap-\d|text-(?:xs|sm|base|lg|xl)|bg-[a-z]|rounded(?:-[a-z]+)?|(?:sm|md|lg|dark|hover):[a-z])['" ]/, `${file}: a Tailwind class`);
    for (const m of text.matchAll(/from '([^']+)'/g)) {
      const from = m[1];
      const ok = from === 'react' || from.startsWith('@base-ui/react/') || from.startsWith('./') || from === '../../board/index.js';
      assert.ok(ok, `${file}: import from ${from}`);
    }
  }
});

test('the sheet of the parts holds no literal colour', () => {
  const text = read('parts/parts.css').replace(/\/\*[\s\S]*?\*\//g, '');
  assert.doesNotMatch(text, /#[0-9a-fA-F]{3,8}\b|rgba?\(|hsla?\(/);
});

test('the sheets switch motion off for a reader who asks for less', () => {
  assert.match(read('look/parts.css'), /prefers-reduced-motion: reduce/);
  const parts = read('parts/parts.css');
  assert.match(parts, /prefers-reduced-motion: reduce/);
  const moving = [...parts.matchAll(/([^{}]+)\{[^}]*transition:[^}]*\}/g)].map((m) => m[1].trim());
  const calm = parts.slice(parts.indexOf('prefers-reduced-motion'));
  for (const selector of moving) for (const one of selector.split(',')) assert.ok(calm.includes(one.trim().split(/[\s[:]/)[0]), `${one} moves and is not switched off`);
});

test('the sample data and the page name no real path, host or mail address', () => {
  const text = read('parts/reference/sample-board.json') + read('parts/reference/main.tsx');
  assert.doesNotMatch(text, /\/Users\/|\/home\/|\/srv\/|[\w.]+@[\w-]+\.(com|org|net|io)\b|github\.com/);
  for (const m of text.matchAll(/https?:\/\/([^/"\s]+)/g)) assert.equal(m[1], 'example.invalid');
});

// ---------- design values come from tokens ----------
// A new look goes in by exchanging the token files: themes/*.json (and themes.css made from them), scale.css and
// depth.css. These tests check that the sheets read every design value from a token. They never check which value.

/** The text of a sheet without comments, url(...) and var(...); the start of what is checked. */
const bare = (text) => text.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '));
const closeOf = (s, i) => { let d = 1; while (i < s.length && d) { d += s[i] === '(' ? 1 : s[i] === ')' ? -1 : 0; i++; } return i; };
/** A value without url(...) and var(...); the fallback of a var(...) stays, because it is shown when the token is not set. */
const withoutCalls = (value) => {
  let out = '', i = 0;
  for (const m of value.matchAll(/\b(?:url|var)\(/g)) {
    if (m.index < i) continue;
    out += value.slice(i, m.index) + ' ';
    const from = m.index + m[0].length;
    i = closeOf(value, from);
    if (m[0] === 'var(') {
      const inner = value.slice(from, i - 1);
      let depth = 0, comma = -1;
      for (let k = 0; k < inner.length && comma < 0; k++) {
        depth += inner[k] === '(' ? 1 : inner[k] === ')' ? -1 : 0;
        if (inner[k] === ',' && depth === 0) comma = k;
      }
      if (comma >= 0) out += withoutCalls(inner.slice(comma + 1)) + ' ';
    }
  }
  return out + value.slice(i);
};
const KINDS = [
  [/^font-size$/, 'size of type'], [/^font-weight$/, 'weight'], [/^font$/, 'font'], [/^line-height$/, 'line height'],
  [/^letter-spacing$/, 'letter spacing'],
  [/^(padding|margin|gap|row-gap|column-gap|inset|top|right|bottom|left|padding-.*|margin-.*|inset-.*|scroll-.*|text-indent|outline-offset)$/, 'space'],
  [/^(width|height|min-.*|max-.*|flex|flex-basis|grid-template-.*|grid-auto-.*|block-size|inline-size)$/, 'size'],
  [/^border-.*radius$/, 'radius'], [/^(box-shadow|text-shadow)$/, 'shadow'],
  [/^(border|border-(?!.*radius).*|outline|outline-width|stroke-width|text-decoration.*)$/, 'line'],
  [/^(color|background|background-color|background-image|fill|stroke|caret-color|accent-color|border-color|outline-color)$/, 'colour'],
  [/^(transition|transition-duration|transition-delay|transition-timing-function|animation|animation-duration|animation-delay|animation-timing-function)$/, 'motion'],
  [/^(transform|translate)$/, 'move'],
];
/** Custom properties that a sheet sets for its own rules. Any other custom property in a sheet is checked as 'custom':
 *  it may hold no colour and no length, because a token file is the place for those. */
const LOCAL = { '--cl': 'size', '--cell': 'space' };
const kindOf = (prop) => LOCAL[prop] ?? (prop.startsWith('--cf-shadow-') ? 'shadow' : prop.startsWith('--') ? 'custom' : KINDS.find(([rx]) => rx.test(prop))?.[1] ?? null);
const UNITS = 'px|rem|em|ex|ch|cap|ic|lh|rlh|vw|vh|vi|vb|vmin|vmax|dvw|dvh|dvi|dvb|dvmin|dvmax|svw|svh|svi|svb|svmin|svmax|lvw|lvh|lvi|lvb|lvmin|lvmax|cqw|cqh|cqi|cqb|cqmin|cqmax|pt|pc|cm|mm|in|q|ms|s|%';
/** A CSS number: digits with an optional fraction, or a bare fraction, with an optional exponent (1e2, 2.5E-1). */
const NUMBER = '(?:\\d+\\.?\\d*|\\.\\d+)(?:e[+-]?\\d+)?';
const LITERAL = new RegExp(`#[0-9a-fA-F]{3,8}\\b|\\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\\([^)]*\\)|\\bcubic-bezier\\([^)]*\\)|(?<![\\w.#-])-?${NUMBER}(?:${UNITS})(?![\\w-])|(?<![\\w.#%-])-?${NUMBER}(?![\\w.%(-])`, 'gi');
/** The named colours of CSS. transparent and currentColor stay allowed: they carry no colour of a look. */
const NAMED = new RegExp(`(?<![\\w-])(?:${'aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen'.replace(/ /g, '|')})(?![\\w-])`, 'gi');

/** Every literal design value of a declaration, as words that say where it is. Mirrors what may stay fixed:
 *  zero, 100 % and 50 %, a hairline of 1 to 3 px in a border, outline or 0 0 0 ring (the tokens have no line width),
 *  a 1 px hidden box, and the drawing geometry of a mark in a background.
 *  Not checked, because they hold no value of a look: z-index, opacity, order and flex grow or shrink factors,
 *  counts in repeat() and fr shares of a grid, aspect-ratio, angles and scale factors of a transform (its lengths
 *  are checked), the drawing paths of an inline SVG image, the system colours of forced
 *  colours (Canvas, CanvasText and the like) and a unitless number in a custom property. */
const literalsOf = (prop, value) => {
  const kind = kindOf(prop);
  if (!kind) return [];
  const v = withoutCalls(value), found = [];
  if (['colour', 'line', 'shadow', 'custom'].includes(kind)) for (const m of v.matchAll(NAMED)) found.push(m[0]);
  const mixes = [...v.matchAll(/\bcolor-mix\(/g)].map((m) => [m.index, closeOf(v, m.index + m[0].length)]);
  for (const m of v.matchAll(LITERAL)) {
    const lit = m[0], inMix = mixes.some(([a, b]) => m.index > a && m.index < b);
    if (/^#|^[a-z-]+\(/i.test(lit)) { found.push(lit); continue; }
    if (kind === 'motion') { if (/\d(?:m?s)$/i.test(lit) && Number(lit.replace(/m?s$/i, '')) !== 0) found.push(lit); continue; }
    if (kind === 'custom' && !/[a-z%]$/i.test(lit)) continue;
    const unit = lit.match(/[a-z%]+$/)?.[0] ?? '';
    const num = Number(lit.replace(/[a-z%]+$/, ''));
    if (unit === '') {
      const after = /\/\s*$/.test(v.slice(0, m.index));
      if (kind === 'weight' || kind === 'line height' || (kind === 'font' && (after || /^[1-9]00$/.test(lit)))) found.push(lit);
      continue;
    }
    if (inMix && unit === '%') { found.push(lit); continue; }
    if (num === 0 || /^-?(?:100%|50%|100[dsl]?v[hwib])$/i.test(lit)) continue;
    if (kind === 'colour') continue;
    if (kind === 'move') { found.push(lit); continue; }
    const hair = unit === 'px' && [1, 2, 3].includes(Math.abs(num));
    if (hair && (kind === 'line' || prop === 'outline-offset')) continue;
    if (hair && kind === 'shadow' && /(?:^|[ ,])0 0 0 $/.test(v.slice(0, m.index))) continue;
    if (lit === '1px' && (prop === 'width' || prop === 'height')) continue;
    found.push(lit);
  }
  return found;
};
/** Declarations of a sheet with their line. In depth.css only the rules count: sections 1 to 3 are its tokens. */
const declarations = (path) => {
  const raw = read(path), text = bare(raw);
  const from = path === 'look/depth.css' ? raw.indexOf('/* ---------- 4.') : 0;
  return [...text.matchAll(/(?<=[{;])\s*([-a-zA-Z0-9]+)\s*:\s*([^;{}]*)/g)]
    .filter((m) => m.index >= from)
    .map((m) => ({ prop: m[1], value: m[2], line: text.slice(0, m.index).split('\n').length + (m[0].match(/^\s*/)[0].split('\n').length - 1) }));
};

test('the sheets read every type size, weight, line height, letter spacing, space, size, radius, shadow and colour from a token', () => {
  const fixed = [];
  for (const path of ['look/parts.css', 'parts/parts.css', 'look/depth.css']) {
    for (const { prop, value, line } of declarations(path)) for (const lit of literalsOf(prop, value)) fixed.push(`${path}:${line} ${prop}: ${lit}`);
  }
  assert.deepEqual(fixed, [], `${fixed.length} values are written as literals instead of tokens`);
});

test('the check of literals sees flex shorthands, custom properties, named colours, motion and every length unit', () => {
  const seen = (prop, value) => literalsOf(prop, value).length > 0;
  for (const [prop, value] of [
    ['flex', '1 1 calc(5 * 3px)'], ['flex', '0 0 12rem'], ['--gutter', '14px'], ['--ink', 'rgb(0 0 0 / .5)'], ['--ink', 'hsl(0 0% 0%)'],
    ['--ink', 'Navy'], ['color', 'white'], ['background', 'oklch(50% .1 200)'], ['border', '1px solid tomato'],
    ['box-shadow', '0 0 0 2px black'], ['height', '60dvh'], ['max-height', '40svh'], ['width', '30vmin'], ['width', '20cqi'],
    ['padding', '1ex'], ['margin', '2lh'], ['font-size', '11pt'], ['transition', 'opacity 120ms'], ['animation', 'spin 1s linear'],
    ['transition', 'transform var(--cf-dur-1, 140ms)'], ['transition-timing-function', 'cubic-bezier(.2, .7, .2, 1)'],
    ['transform', 'translateY(-2px)'], ['transform', 'translateX(24px) rotate(45deg)'],
    ['font-size', '1e2px'], ['width', '2.5E1rem'], ['margin', '-1e1px'], ['line-height', '1e0'], ['--gutter', '1.4e+1px'],
  ]) assert.ok(seen(prop, value), `${prop}: ${value} is not seen`);
  for (const [prop, value] of [
    ['flex', '1'], ['flex', '1 1 0'], ['--n', '3'], ['color', 'transparent'], ['color', 'currentColor'], ['height', '100dvh'],
    ['transition', 'opacity var(--cf-dur-1) var(--cf-ease)'], ['transition', 'none'], ['border', '1px solid var(--cf-line)'],
    ['transform', 'rotate(45deg)'], ['transform', 'translateY(calc(-1 * var(--cf-move-1)))'], ['transform', 'none'],
  ]) assert.deepEqual(literalsOf(prop, value), [], `${prop}: ${value} holds no design value`);
});

test('the paper colours of depth.css read tokens', () => {
  const print = read('look/depth.css').match(/\[data-cf-theme\]\[data-cf-theme\]\[data-cf-theme\] \{ --cf-text:[^}]*\}/)?.[0] ?? '';
  assert.ok(print.length > 0, 'the paper rule for Clear is missing');
  assert.doesNotMatch(print, /#[0-9a-fA-F]{3,8}\b/);
});

test('every token that the sheets read from the scale is defined in scale.css', () => {
  const scale = read('look/scale.css');
  const defined = new Set([...scale.matchAll(/(--cf-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));
  const used = new Set();
  for (const path of ['look/parts.css', 'parts/parts.css', 'look/depth.css']) {
    for (const m of read(path).matchAll(/var\((--cf-(?:fw|fs-x|lh|ls|space|size|basis|move|radius-x|stroke|shadow-x|mix|print|paper|on-bar|shade-press)[a-z0-9-]*)\)/g)) used.add(m[1]);
  }
  assert.ok(used.size > 100);
  for (const name of used) assert.ok(defined.has(name), `${name} is read but not defined in scale.css`);
});

test('every --cf- name a sheet reads without a fallback is set by a theme or a sheet of the look', () => {
  const sheets = ['look/themes.css', 'look/scale.css', 'look/depth.css', 'look/parts.css', 'look/icons.css', 'parts/parts.css'];
  const text = sheets.map((p) => read(p).replace(/\/\*[\s\S]*?\*\//g, '')).join('\n');
  const set = new Set([...text.matchAll(/(--cf-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));
  const unset = new Set();
  for (const m of text.matchAll(/var\((--cf-[a-z0-9-]+)\s*\)/g)) if (!set.has(m[1])) unset.add(m[1]);
  assert.deepEqual([...unset].sort(), [], 'read but never set, so the declaration has no effect');
});

test('cf-ui.css loads the token files before the sheets that read them', () => {
  const order = [...read('look/cf-ui.css').matchAll(/@import "([^"]+)"/g)].map((m) => m[1]);
  for (const [a, b] of [['themes.css', 'scale.css'], ['scale.css', 'depth.css'], ['scale.css', 'parts.css']]) {
    assert.ok(order.indexOf(a) >= 0 && order.indexOf(a) < order.indexOf(b), `${a} before ${b}`);
  }
});

const clear = JSON.parse(read('look/themes/clear.json'));
const same = (a, b) => String(a).toLowerCase().replace(/^#(.)(.)(.)$/, '#$1$1$2$2$3$3') === String(b).toLowerCase().replace(/^#(.)(.)(.)$/, '#$1$1$2$2$3$3');

test('the terminal colours are the colours of the Clear theme', () => {
  const role = { text: 'text', muted: 'text-muted', positive: 'positive', info: 'info', warning: 'warning', danger: 'danger', command: 'accent' };
  const { colours } = JSON.parse(read('look/terminal.json'));
  for (const mode of ['light', 'dark']) {
    for (const [name, value] of Object.entries(colours[mode])) {
      assert.ok(role[name], `terminal colour ${name} has no Clear role`);
      assert.ok(same(value, clear[mode][role[name]]), `terminal ${mode}.${name} is not Clear ${mode}.${role[name]}`);
    }
  }
});

test('the paper colours in scale.css are the light colours of the Clear theme', () => {
  const prints = [...read('look/scale.css').matchAll(/--cf-print-([a-z-]+):\s*([^;]+);/g)].filter((m) => m[1] !== 'ground');
  assert.ok(prints.length >= 9);
  for (const [, role, value] of prints) assert.ok(same(value.trim(), clear.light[role]), `paper ${role} is not Clear light ${role}`);
});

test('radius.json names the same corners as the theme files', () => {
  const { themes } = JSON.parse(read('look/radius.json'));
  const keys = readdirSync(new URL('look/themes/', ui)).map((f) => f.replace(/\.json$/, '')).sort();
  assert.deepEqual(Object.keys(themes).sort(), keys);
  for (const key of keys) assert.deepEqual(themes[key].values, JSON.parse(read(`look/themes/${key}.json`)).corners, key);
});
