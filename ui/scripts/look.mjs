#!/usr/bin/env node
// Run in ui/ after an exchange of the token files: `node scripts/look.mjs`, or add `--check` to only report.
// It makes from look/themes/*.json: look/themes.css, the corners in look/radius.json, the colours in
// look/terminal.json and the paper colours in look/scale.css (both from Clear). Then it writes the
// checksums of look/MANIFEST.json and MANIFEST.json. It holds no design value of its own.
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

/** The order of the themes in themes.css; a theme not named here follows in the order of its key. */
const ORDER = ['clear', 'mulberry', 'almanac', 'console', 'ember'];
/** Roles that depth.css derives from: themes.css names them --r-<role>, every other role --cf-<role>. */
const RAW = new Set(['surface-subtle', 'canvas', 'surface', 'surface-raised', 'surface-overlay', 'text-muted', 'border',
  'border-strong', 'border-control', 'accent-ink', 'positive', 'warning', 'danger', 'info']);
/** The terminal colour names and the Clear role each one shows. */
const TERMINAL = { text: 'text', muted: 'text-muted', positive: 'positive', info: 'info', warning: 'warning', danger: 'danger', command: 'accent' };
/** Files below look/ that its own list leaves out: the list itself, and states.json (see the look-faults test). */
const LOOK_LEFT_OUT = new Set(['MANIFEST.json', 'states.json']);

const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');
const indentOf = (text) => text.match(/\n( +)"/)?.[1].length ?? 1;
const json = (value, like) => `${JSON.stringify(value, null, indentOf(like))}\n`;
const filesBelow = (root, folder) => readdirSync(join(root, folder), { withFileTypes: true })
  .filter((e) => !e.name.startsWith('.'))
  .flatMap((e) => (e.isDirectory() ? filesBelow(root, `${folder}/${e.name}`) : [`${folder}/${e.name}`]));
const bySegments = (a, b) => {
  const x = a.split('/'), y = b.split('/');
  for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
  return x.length - y.length;
};

function themesOf(root) {
  const keys = readdirSync(join(root, 'look/themes')).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -5));
  const rank = (k) => (ORDER.includes(k) ? ORDER.indexOf(k) : ORDER.length);
  keys.sort((a, b) => rank(a) - rank(b) || (a < b ? -1 : a > b ? 1 : 0));
  return keys.map((key) => JSON.parse(readFileSync(join(root, `look/themes/${key}.json`), 'utf8')));
}

function themesCss(themes) {
  const lines = ['/* Made by scripts/look.mjs from themes/*.json. Change the theme file, then run node scripts/look.mjs. */'];
  for (const theme of themes) {
    for (const mode of ['light', 'dark']) {
      const props = [
        ...Object.entries(theme.typefaces).map(([name, value]) => `--cf-${name}:${value}`),
        ...Object.entries(theme.corners).map(([name, value]) => `--cf-radius-${name}:${value}px`),
        `--cf-radius-chip:${theme.corners.pill}px`,
        ...Object.entries(theme[mode]).map(([role, value]) => `--${RAW.has(role) ? 'r' : 'cf'}-${role}:${value}`),
        `color-scheme:${mode}`,
      ];
      lines.push(`[data-cf-look="${theme.key}"][data-cf-theme="${mode}"]{${props.join(';')}}`);
    }
  }
  return `${lines.join('\n')}\n`;
}

function radiusJson(text, themes) {
  const radius = JSON.parse(text);
  const old = radius.themes ?? {};
  // Keep the order of the file; a new theme goes last, a removed one goes.
  const keys = [...Object.keys(old).filter((k) => themes.some((t) => t.key === k)), ...themes.map((t) => t.key).filter((k) => !(k in old))];
  radius.themes = Object.fromEntries(keys.map((k) => [k, { ...(old[k] ?? {}), values: themes.find((t) => t.key === k).corners }]));
  return json(radius, text);
}

function terminalJson(text, clear) {
  const terminal = JSON.parse(text);
  for (const mode of ['light', 'dark']) {
    terminal.colours[mode] = Object.fromEntries(Object.keys(terminal.colours[mode]).map((name) => {
      if (!(name in TERMINAL)) throw new Error(`terminal colour ${name} has no Clear role`);
      return [name, clear[mode][TERMINAL[name]]];
    }));
  }
  return json(terminal, text);
}

/** The paper colours: every --cf-print-<role> whose role Clear has in light takes Clear's value. */
const scaleCss = (text, clear) => text.replace(/(--cf-print-([a-z-]+):\s*)([^;]+);/g,
  (all, head, role) => (role in clear.light ? `${head}${clear.light[role]};` : all));

/** Every file this command writes, with its new text, in the order they must be written. */
export function planLook(root) {
  const at = (p) => join(root, p);
  const disk = (p) => readFileSync(at(p), 'utf8');
  const themes = themesOf(root);
  const clear = themes.find((t) => t.key === 'clear');
  if (!clear) throw new Error('look/themes/clear.json is missing: the terminal and paper colours come from it');
  const made = new Map([
    ['look/themes.css', themesCss(themes)],
    ['look/radius.json', radiusJson(disk('look/radius.json'), themes)],
    ['look/terminal.json', terminalJson(disk('look/terminal.json'), clear)],
    ['look/scale.css', scaleCss(disk('look/scale.css'), clear)],
  ]);
  const bytes = (p) => (made.has(p) ? Buffer.from(made.get(p)) : readFileSync(at(p)));

  const innerText = disk('look/MANIFEST.json');
  const inner = JSON.parse(innerText);
  const innerFiles = filesBelow(root, 'look').map((p) => p.slice('look/'.length)).filter((p) => !LOOK_LEFT_OUT.has(p)).sort(bySegments);
  inner.files = Object.fromEntries(innerFiles.map((p) => [p, sha(bytes(`look/${p}`))]));
  made.set('look/MANIFEST.json', json(inner, innerText));

  const outerText = disk('MANIFEST.json');
  const outer = JSON.parse(outerText);
  outer.version = JSON.parse(disk('package.json')).version;
  const copied = [...filesBelow(root, 'look'), ...filesBelow(root, 'board'), ...filesBelow(root, 'parts/src'), 'parts/parts.css', 'package.json', 'tsconfig.json'].sort();
  outer.files = Object.fromEntries(copied.map((p) => [p, sha(bytes(p))]));
  made.set('MANIFEST.json', json(outer, outerText));
  return made;
}

/** The files whose text on disk differs from what the command would write. */
export function drift(root) {
  return [...planLook(root)].filter(([p, text]) => !existsSync(join(root, p)) || readFileSync(join(root, p), 'utf8') !== text).map(([p]) => p);
}

/** Writes every file of the plan and returns the ones that changed. */
export function writeLook(root) {
  const changed = drift(root);
  for (const [p, text] of planLook(root)) if (changed.includes(p)) writeFileSync(join(root, p), text);
  return changed;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const check = process.argv.includes('--check');
  const files = check ? drift(root) : writeLook(root);
  if (files.length === 0) console.log('look: every made file and both checksum lists are current');
  else console.log(`look: ${check ? 'not current' : 'wrote'}: ${files.join(', ')}`);
  if (check && files.length) process.exitCode = 1;
}
