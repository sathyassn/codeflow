import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, copyFile, writeFile, readFile, rm, access } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { tmpdir } from 'node:os';

const FAKE_SEARCH_SCRIPT = `const base = import.meta.url.slice(0, -"pagefind.js".length);
export async function search(word) {
  const data = async () => JSON.parse((await (await fetch(base + "fragment/en_page.pf_fragment")).text()).slice(12));
  return { results: (await data()).content.includes(word) ? [{ id: "en_page", data }] : [] };
}
`;

function fakeAstroBuild({ emptyOn }) {
  return `import {existsSync,mkdirSync,readFileSync,writeFileSync,appendFileSync} from 'node:fs';
const owner=JSON.parse(readFileSync('.portal/workflow.lock'));
appendFileSync('sequence.jsonl',JSON.stringify({stage:process.argv[2],token:owner.token})+'\\n');
if(process.argv[2]==='build'){
  let count=0;
  try{count=Number(readFileSync('build-count','utf8'));}catch{}
  count+=1;
  writeFileSync('build-count',String(count));
  if(count===2 && existsSync('dist/stale-from-first.txt')) process.exit(2);
  mkdirSync('dist/orient/product',{recursive:true});
  mkdirSync('dist/pagefind/fragment',{recursive:true});
  writeFileSync('dist/orient/product/index.html','<h1>Fixture</h1>');
  if(count===1) writeFileSync('dist/stale-from-first.txt','stale');
  const empty=${JSON.stringify(emptyOn)}.includes(count);
  writeFileSync('dist/pagefind/pagefind.js',${JSON.stringify(FAKE_SEARCH_SCRIPT)});
  writeFileSync('dist/pagefind/pagefind-entry.json',empty?'':JSON.stringify({version:'1.5.2',languages:{en:{hash:'en_1',wasm:'en',page_count:1}}}));
  writeFileSync('dist/pagefind/pagefind.en_1.pf_meta','meta');
  writeFileSync('dist/pagefind/wasm.en.pagefind','wasm');
  writeFileSync('dist/pagefind/fragment/en_page.pf_fragment','pagefind_dcd'+JSON.stringify({url:'/orient/product/',content:'Ready.'}));
}
`;
}

async function fixture(action, { siteSearch = false, astroScript = null } = {}) {
  const root = await mkdtemp(join(tmpdir(), 'portal-verify-test-'));
  try {
    await mkdir(join(root, 'scripts'));
    await mkdir(join(root, 'node_modules/astro/bin'), { recursive: true });
    for (const file of ['workflow.mjs', 'publication.mjs', 'child-lifecycle.mjs', 'process-environment.mjs', 'runtime-scripts.mjs', 'runtime-scripts.json']) await copyFile(resolve('docs-portal/scripts', file), join(root, 'scripts', file));
    await mkdir(join(root, 'public'));
    await copyFile(resolve('docs-portal/public/tokens.js'), join(root, 'public/tokens.js'));
    await writeFile(join(root, 'scripts/lib.mjs'), `export {compareDeterministicText, portablePathKey, safeRelative, PORTAL_THEMES, sha256} from ${JSON.stringify(pathToFileURL(resolve('docs-portal/scripts/lib.mjs')).href)};\nexport const SITE_SEARCH = ${siteSearch};\n`);
    const record = `import {readFileSync,appendFileSync} from 'node:fs';\nconst owner=JSON.parse(readFileSync('.portal/workflow.lock'));\nappendFileSync('sequence.jsonl',JSON.stringify({stage:STAGE,token:owner.token})+'\\n');\n`;
    for (const stage of ['adapter', 'evidence']) await writeFile(join(root, `scripts/${stage}.mjs`), record.replace('STAGE', JSON.stringify(stage)));
    await writeFile(join(root, 'node_modules/astro/bin/astro.mjs'), astroScript ?? (record.replace('STAGE', 'process.argv[2]') + "if(process.argv[2]==='build' && requireFailure()) process.exit(1); function requireFailure(){try{readFileSync('fail-build');return true;}catch{return false;}}\n"));
    await action(root);
  } finally { await rm(root, { recursive: true, force: true }); }
}

// Where writers cannot be followed to their descendants (Windows) the workflow
// keeps its lease after a writer ran, so a contender waits for the age rule.
async function leaseAfterRun(root) {
  if (process.platform === 'win32') await access(join(root, '.portal/workflow.lock'));
  else await assert.rejects(access(join(root, '.portal/workflow.lock')));
}

test('verify runs adapter once and check build evidence under one lease', async () => {
  await fixture(async root => {
    const result = spawnSync(process.execPath, ['scripts/workflow.mjs', 'verify'], { cwd: root, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    const rows = (await readFile(join(root, 'sequence.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
    assert.deepEqual(rows.map(r => r.stage), ['adapter', 'check', 'build', 'evidence']);
    assert.equal(new Set(rows.map(r => r.token)).size, 1);
    await leaseAfterRun(root);
  });
});

test('verify stops on build failure and releases its lease, except where Windows keeps it', async () => {
  await fixture(async root => {
    await writeFile(join(root, 'fail-build'), 'fail');
    const result = spawnSync(process.execPath, ['scripts/workflow.mjs', 'verify'], { cwd: root, encoding: 'utf8' });
    assert.notEqual(result.status, 0);
    const rows = (await readFile(join(root, 'sequence.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
    assert.deepEqual(rows.map(r => r.stage), ['adapter', 'check', 'build']);
    await leaseAfterRun(root);
  });
});

test('build retries once from a clean dist when the first search index file is empty', async () => {
  await fixture(async root => {
    const result = spawnSync(process.execPath, ['scripts/workflow.mjs', 'build'], { cwd: root, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    const rows = (await readFile(join(root, 'sequence.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
    assert.deepEqual(rows.map(r => r.stage), ['adapter', 'build', 'build', 'evidence']);
    assert.ok(result.stderr.includes('dist/pagefind/pagefind-entry.json is empty'), result.stderr);
    await leaseAfterRun(root);
  }, { siteSearch: true, astroScript: fakeAstroBuild({ emptyOn: [1] }) });
});

test('build fails after one retry when the search index file is empty twice', async () => {
  await fixture(async root => {
    const result = spawnSync(process.execPath, ['scripts/workflow.mjs', 'build'], { cwd: root, encoding: 'utf8' });
    assert.notEqual(result.status, 0, result.stderr);
    const rows = (await readFile(join(root, 'sequence.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
    assert.deepEqual(rows.map(r => r.stage), ['adapter', 'build', 'build']);
    assert.ok(result.stderr.includes('dist/pagefind/pagefind-entry.json is empty'), result.stderr);
    await leaseAfterRun(root);
  }, { siteSearch: true, astroScript: fakeAstroBuild({ emptyOn: [1, 2] }) });
});
