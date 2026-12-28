// The command that follows an exchange of the token files: `node scripts/look.mjs` in ui/.
// These tests never name a design value; they change one relative to what the theme holds.
import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { drift, writeLook } from '../../scripts/look.mjs';

const ui = fileURLToPath(new URL('../../', import.meta.url));

test('the files made from the theme files and both checksum lists are current', () => {
  assert.deepEqual(drift(ui), [], 'run node scripts/look.mjs in ui/');
});

test('a changed theme file reaches themes.css, radius.json, the terminal and paper colours and both checksum lists', () => {
  const root = mkdtempSync(join(tmpdir(), 'cf-ui-look-'));
  try {
    for (const part of ['look', 'board', 'parts/src', 'parts/parts.css', 'package.json', 'tsconfig.json', 'MANIFEST.json']) {
      cpSync(join(ui, part), join(root, part), { recursive: true });
    }
    const path = join(root, 'look/themes/clear.json');
    const clear = JSON.parse(readFileSync(path, 'utf8'));
    const card = clear.corners.card + 1;
    clear.corners.card = card;
    clear.light['accent-ink'] = clear.light.danger;
    clear.dark.accent = clear.dark.danger;
    writeFileSync(path, `${JSON.stringify(clear, null, 1)}\n`);
    assert.ok(drift(root).length >= 5, 'the copies still hold the old values');

    writeLook(root);
    assert.deepEqual(drift(root), []);
    const read = (p) => readFileSync(join(root, p), 'utf8');
    const rules = read('look/themes.css').split('\n').filter((l) => l.startsWith('[data-cf-look="clear"]'));
    assert.equal(rules.length, 2);
    for (const rule of rules) assert.ok(rule.includes(`--cf-radius-card:${card}px;`), rule.slice(0, 60));
    assert.ok(rules[0].includes(`--r-accent-ink:${clear.light.danger};`));
    assert.equal(JSON.parse(read('look/radius.json')).themes.clear.values.card, card);
    assert.equal(JSON.parse(read('look/terminal.json')).colours.dark.command, clear.dark.danger);
    assert.match(read('look/scale.css'), new RegExp(`--cf-print-accent-ink: ${clear.light.danger};`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('the licence of Source Serif 4 names its real copyright holders', () => {
  const text = readFileSync(join(ui, 'look/licences/source-serif-4.txt'), 'utf8');
  assert.match(text.split('\n')[0], /^Copyright 2014 The Source Serif 4 Project Authors/);
  assert.match(text, /Adobe Systems Incorporated .*Reserved Font Name .Source./);
  assert.doesNotMatch(text, /Google/);
  assert.match(text, /SIL OPEN FONT LICENSE Version 1\.1/);
});
