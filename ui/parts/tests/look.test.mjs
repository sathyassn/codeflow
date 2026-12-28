// The command that follows an exchange of the token files: `node scripts/look.mjs` in ui/.
// These tests never name a design value; they change one relative to what the theme holds.
import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { drift, writeLook } from '../../scripts/look.mjs';

const ui = fileURLToPath(new URL('../../', import.meta.url));

/** A throwaway copy of the files the program reads and writes; `use(root)` runs on it, then the copy goes. */
const inCopy = (use) => {
  const root = mkdtempSync(join(tmpdir(), 'cf-ui-look-'));
  try {
    for (const part of ['look', 'board', 'parts/src', 'parts/parts.css', 'package.json', 'tsconfig.json', 'MANIFEST.json']) {
      cpSync(join(ui, part), join(root, part), { recursive: true });
    }
    use(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};
const readAt = (root, p) => readFileSync(join(root, p), 'utf8');
const themeAt = (root, key) => JSON.parse(readAt(root, `look/themes/${key}.json`));
const writeTheme = (root, theme) => writeFileSync(join(root, `look/themes/${theme.key}.json`), `${JSON.stringify(theme, null, 1)}\n`);
/** The Clear role that each terminal colour shows; the same contract as in sheet.test.mjs. */
const TERMINAL_ROLE = { text: 'text', muted: 'text-muted', positive: 'positive', info: 'info', warning: 'warning', danger: 'danger', command: 'accent' };
/** A colour that no theme file holds, written as rgb(...). */
const unusedColour = (root) => {
  const all = readdirSync(join(root, 'look/themes')).map((f) => readAt(root, `look/themes/${f}`)).join('\n');
  for (let n = 1; ; n++) { const c = `rgb(${n} ${n} ${n})`; if (!all.includes(c)) return c; }
};

test('the files made from the theme files and both checksum lists are current', () => {
  assert.deepEqual(drift(ui), [], 'run node scripts/look.mjs in ui/');
});

test('a changed theme file reaches themes.css, radius.json, the terminal and paper colours and both checksum lists', () => {
  inCopy((root) => {
    const clear = themeAt(root, 'clear');
    const card = clear.corners.card + 1;
    const ink = unusedColour(root);
    clear.corners.card = card;
    clear.light['accent-ink'] = ink;
    clear.dark.accent = ink;
    writeTheme(root, clear);

    // Which files must change follows from the roles that changed, read from the files themselves:
    // themes.css and both checksum lists always, radius.json for a corner, scale.css for a role it has a paper
    // colour for, terminal.json for a dark role whose colour the terminal shows.
    const prints = new Set([...readAt(root, 'look/scale.css').matchAll(/--cf-print-([a-z-]+):/g)].map((m) => m[1]));
    const shown = Object.keys(JSON.parse(readAt(root, 'look/terminal.json')).colours.dark).filter((name) => TERMINAL_ROLE[name] === 'accent');
    const expected = ['look/themes.css', 'look/MANIFEST.json', 'MANIFEST.json', 'look/radius.json'];
    if (prints.has('accent-ink')) expected.push('look/scale.css');
    if (shown.length) expected.push('look/terminal.json');
    assert.deepEqual(drift(root).sort(), expected.sort());

    writeLook(root);
    assert.deepEqual(drift(root), []);
    // Compared as text, never as a pattern: a colour such as rgb(...) holds characters a pattern reads as syntax.
    const rules = readAt(root, 'look/themes.css').split('\n').filter((l) => l.startsWith('[data-cf-look="clear"]'));
    assert.equal(rules.length, 2);
    for (const rule of rules) assert.ok(rule.includes(`--cf-radius-card:${card}px;`), rule.slice(0, 60));
    assert.ok(rules[0].includes(`--r-accent-ink:${ink};`));
    assert.ok(rules[1].includes(`--cf-accent:${ink};`));
    assert.equal(JSON.parse(readAt(root, 'look/radius.json')).themes.clear.values.card, card);
    if (prints.has('accent-ink')) assert.ok(readAt(root, 'look/scale.css').includes(`--cf-print-accent-ink: ${ink};`));
    for (const name of shown) assert.equal(JSON.parse(readAt(root, 'look/terminal.json')).colours.dark[name], ink);
  });
});

test('the licence of Source Serif 4 names its real copyright holders', () => {
  const text = readFileSync(join(ui, 'look/licences/source-serif-4.txt'), 'utf8');
  assert.match(text.split('\n')[0], /^Copyright 2014 The Source Serif 4 Project Authors/);
  assert.match(text, /Adobe Systems Incorporated .*Reserved Font Name .Source./);
  assert.doesNotMatch(text, /Google/);
  assert.match(text, /SIL OPEN FONT LICENSE Version 1\.1/);
});
