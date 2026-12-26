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
