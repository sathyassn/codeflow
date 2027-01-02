import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { EventEmitter, once } from "node:events";
import { existsSync } from "node:fs";
import { chmod, cp, link, lstat, mkdtemp, mkdir, readFile, readdir, realpath, rename, rm, symlink, utimes, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { amendmentHeadings, checkoutEquivalentBytes, collectPageIds, committedDirectoryPaths, compareBacklinks, compareDeterministicText, compareIdAwareText, decorateAltitude, excerptFor, extractPageRelationships, headingAnchors, localRouteFor, parseMarkdown, pinnedSourceUrl, recordFilesFor, recoverUnavailableIds, referencedIds, renderStageFences, rewriteRepositoryMarkdown, safeRelative, sha256, stripLeadingTitleHeading, titleFor, validateBase, validatePageMetadata, validatePortalConfig, validatePrimitiveTokens, validateRecordsSwitch, validRepositoryUrl, withBase } from "../scripts/lib.mjs";
import { assertExpectedPageArtifacts, assertSearchIndex, assertToolOutputRoots, collectBuiltArtifacts, hashBoundedRegularFile, publishOwnedCorpus, readBoundedRegularFile, recoverOwnedCorpus, withWorkflowLease } from "../scripts/publication.mjs";
import { boundedPathspecBatches, GitSnapshot, hardenedGitEnvironment } from "../scripts/git-snapshot.mjs";
import { assertEvidenceEnvelope, assertEvidencePageLimits, EVIDENCE_LIMITS } from "../scripts/limits.mjs";
import { assertArtifactClaims, discoverSurfaceRoutes, meaningfulRuntimeDiagnostics, verificationOutcome, writeBrowserEvidence } from "../scripts/browser-verify.mjs";
import { assertReviewedInstallScripts, REVIEWED_IGNORED_LIFECYCLE_SCRIPTS } from "../scripts/install-dependencies.mjs";
import { stopChild } from "../scripts/child-lifecycle.mjs";
import { NOT_RUN, NOT_RUN_EXIT, browserEnvironment, browserPart, hardenedChildEnvironment, isNotRun, launchEngine, startBrowser, startBrowserProfile } from "../scripts/process-environment.mjs";
import { GENERATOR, assertGeneratorIdentity } from "../scripts/generator.mjs";
import { lockDigestFailure, REGENERATE } from "../scripts/runtime-scripts.mjs";
import { adapterPath, buildFixture, commitFixture, configureFixture, git, initializedFixture, portalFixture, runAdapter, runLocalAdapter, selfContainedPortalFixture, starterRoot } from "./portal-fixture.mjs";

const libUrl = new URL("../scripts/lib.mjs", import.meta.url).href;
// Windows can hold a fixture briefly after a child exits; retry busy removals.
const treeRemoval = { recursive: true, force: true, maxRetries: 10, retryDelay: 100 };

test("policy lookup evidence ignores authored tables outside its marked regions", async () => {
  const source = await readFile(new URL("./fixtures/policy-reference-prose.md", import.meta.url), "utf8");
  const root = await portalFixture();
  try {
    await configureFixture(root, { page_classes: [{ source: "docs/policy-reference.md", class: "derived-lookup", derive: "policy-reference" }] });
    await writeFile(path.join(root, "docs/policy-reference.md"), source);
    commitFixture(root, "add policy reference with authored tables");
    runAdapter(root);
    const { pages } = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    const page = pages.find((entry) => entry.source_path === "docs/policy-reference.md");
    // One schema row and the dispatcher's five stages, independent of prose.
    assert.equal(page.lookup.rows, 6);
  } finally { await rm(root, treeRemoval); }
});

test("policy lookup markers select rows independently of headings and prose", async () => {
  const { derivedLookupRowCount, tableRowCount } = await import(libUrl);
  const source = await readFile(new URL("./fixtures/policy-reference-prose.md", import.meta.url), "utf8");
  assert.equal(tableRowCount(source), 17);
  assert.equal(derivedLookupRowCount(source, "policy-reference"), 6);
  assert.equal(derivedLookupRowCount(source.replace("## Git hook stages", "## Renamed stages"), "policy-reference"), 6);
  assert.equal(derivedLookupRowCount(source.replaceAll("\n", "\r\n"), "policy-reference"), 6);
  assert.equal(derivedLookupRowCount(source, "skill-catalog"), 17);
  for (const [begin, end] of [
    ["<!-- codeflow-derived policy-reference begin: ", "<!-- codeflow-derived policy-reference end -->"],
    ["<!-- codeflow-hook-stages begin -->", "<!-- codeflow-hook-stages end -->"],
  ]) {
    for (const invalid of [
      source.replace(begin, ""), source.replace(end, ""),
      `${source}\n${begin}\n`, `${source}\n${end}\n`,
      `${end}\n${source.replace(end, "")}`,
    ]) assert.throws(() => derivedLookupRowCount(invalid, "policy-reference"), /one ordered pair/);
  }
  assert.throws(() => derivedLookupRowCount(source.replace("<!-- codeflow-hook-stages begin -->", "<!-- codeflow-hook-stages begin --> extra"), "policy-reference"), /one ordered pair/);
});

test("failed fixture initialization removes its owned root and preserves siblings", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "codeflow-fixture-cleanup-"));
  let allocated;
  try {
    const sibling = path.join(parent, "keep.txt");
    await writeFile(sibling, "unrelated evidence\n");
    await assert.rejects(initializedFixture(path.join(parent, "owned-"), async (root) => {
      allocated = root;
      await writeFile(path.join(root, ".git"), "invalid git directory\n");
      git(root, ["init", "-q"]);
    }), /invalid gitfile format/);
    assert(allocated);
    await assert.rejects(lstat(allocated), { code: "ENOENT" });
    assert.equal(await readFile(sibling, "utf8"), "unrelated evidence\n");
  } finally { await rm(parent, treeRemoval); }
});

test("actual generator identity is bounded, closed and release-pinned", async () => {
  const packageInfo = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
  assert.deepEqual(GENERATOR, { name: packageInfo.name, version: packageInfo.version });
  const lock = JSON.parse(await readFile(new URL("../package-lock.json", import.meta.url), "utf8"));
  for (const entry of [lock, lock.packages[""]]) {
    assert.deepEqual(GENERATOR, { name: entry.name, version: entry.version });
  }
  assert.doesNotThrow(() => assertGeneratorIdentity({ ...GENERATOR }));
  for (const value of [null, [], {}, { ...GENERATOR, extra: true },
    { ...GENERATOR, name: "@project/fork" }, { ...GENERATOR, version: "0.0.0" },
    { ...GENERATOR, name: " " }, { ...GENERATOR, version: 2 },
    { ...GENERATOR, name: "é".repeat(65) }]) {
    assert.throws(() => assertGeneratorIdentity(value), /generator does not match/);
  }
});

test("an actual fork identity validates its own UTF-8 bounds before module use", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-generator-identity-"));
  try {
    const source = await readFile(new URL("../scripts/generator.mjs", import.meta.url), "utf8");
    const original = `Object.freeze({ name: "${GENERATOR.name}", version: "${GENERATOR.version}" })`;
    for (const [index, [identity, accepted]] of [
      [{ name: " ", version: "2" }, false],
      [{ name: "é".repeat(65), version: "2" }, false],
      [{ name: "fork", version: "x".repeat(129) }, false],
      [{ name: "é".repeat(64), version: "x".repeat(128) }, true],
    ].entries()) {
      const changed = source.replace(original, `Object.freeze(${JSON.stringify(identity)})`);
      assert.notEqual(changed, source);
      const modulePath = path.join(root, `generator-${index}.mjs`);
      await writeFile(modulePath, changed);
      const result = spawnSync(process.execPath, [modulePath], { encoding: "utf8" });
      assert.equal(result.status === 0, accepted, result.stderr);
      if (!accepted) assert.match(result.stderr, /generator does not match this runtime/);
    }
  } finally { await rm(root, treeRemoval); }
});

test("a renamed runtime emits its own identity and rejects substituted evidence", async () => {
  const root = await selfContainedPortalFixture();
  try {
    const identity = {
      name: GENERATOR.name === "@example/project-guide" ? "@example/alternate-guide" : "@example/project-guide",
      version: "7.0.0",
    };
    assert.notDeepEqual(identity, GENERATOR);
    const generatorPath = path.join(root, "scripts/generator.mjs");
    const generatorSource = await readFile(generatorPath, "utf8");
    await writeFile(generatorPath, generatorSource.replace(
      `name: "${GENERATOR.name}", version: "${GENERATOR.version}"`,
      `name: "${identity.name}", version: "${identity.version}"`,
    ));
    const packagePath = path.join(root, "package.json");
    const packageInfo = JSON.parse(await readFile(packagePath, "utf8"));
    Object.assign(packageInfo, identity);
    await writeFile(packagePath, `${JSON.stringify(packageInfo, null, 2)}\n`);
    commitFixture(root, "version project generator");
    runLocalAdapter(root);
    const evidencePath = path.join(root, ".portal/generated/evidence.json");
    const evidence = JSON.parse(await readFile(evidencePath, "utf8"));
    assert.equal(evidence.schema_version, 1);
    assert.deepEqual(evidence.generator, identity);
    evidence.generator = { ...GENERATOR };
    const forged = `${JSON.stringify(evidence, null, 2)}\n`;
    await writeFile(evidencePath, forged);
    const result = spawnSync(process.execPath, [path.join(root, "scripts/evidence.mjs")], { cwd: root, encoding: "utf8" });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /generator does not match this runtime/);
    assert.equal(await readFile(evidencePath, "utf8"), forged);
  } finally { await rm(root, treeRemoval); }
});

test("managed and forked runtimes render their version in pages, stale stubs and the landing", async () => {
  for (const [version, renderedVersion] of [
    ["2.0.0", "2.0.0"],
    ["7.0.0", "7.0.0"],
    ['7--><img src=x>&"\r\n', '7--&gt;&lt;img src=x&gt;&amp;&quot;&#13;&#10;'],
  ]) {
    const root = await selfContainedPortalFixture();
    try {
      const generatorPath = path.join(root, "scripts/generator.mjs");
      const source = await readFile(generatorPath, "utf8");
      const currentVersion = `version: ${JSON.stringify(GENERATOR.version)}`;
      assert(source.includes(currentVersion));
      await writeFile(generatorPath, source.replace(currentVersion, `version: ${JSON.stringify(version)}`));
      await writeFile(path.join(root, "docs/broken.md"), "---\ntitle: [broken\n---\n");
      commitFixture(root, "exercise rendered generator provenance");
      runLocalAdapter(root);
      const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
      assert.equal(evidence.generator.version, version);
      assert.equal(evidence.pages.length, 2);
      assert.equal(evidence.pages.filter((page) => page.stale).length, 1);
      for (const page of evidence.pages) {
        const rendered = await readFile(path.join(root, "src/content/docs", `${page.route}.md`), "utf8");
        const marker = `<!-- codeflow-page-provenance source_sha256=${page.source_sha256} built_from_commit=${evidence.repository.commit} portal_version=${renderedVersion} release_version=none -->`;
        assert(rendered.split("\n").includes(marker), rendered);
        assert(rendered.includes(` · portal <code>${renderedVersion}</code>`), rendered);
        assert(!rendered.includes("<img"), rendered);
      }
      const landing = await readFile(path.join(root, "src/content/docs/index.md"), "utf8");
      assert(landing.includes(` · portal <code>${renderedVersion}</code>`), landing);
      assert(!landing.includes("<img"), landing);
    } finally { await rm(root, treeRemoval); }
  }
});

test("semantic route fixtures stay in parity with the Rust validator", async () => {
  const fixture = JSON.parse(await readFile(new URL("./fixtures/route-contract.json", import.meta.url), "utf8"));
  for (const item of fixture.accepted) {
    assert.equal(localRouteFor(item.source_path, item.source_roots), item.local_route, item.source_path);
  }
  for (const item of fixture.rejected) {
    assert.throws(() => localRouteFor(item.source_path, item.source_roots), new RegExp(item.error), item.source_path);
  }
});

test("safe paths reject traversal and platform separators", () => {
  for (const value of ["../x", "/x", "a/../x", "a\\x", "", ".", "docs/CON.md", "docs/nul.txt", "docs/name. ", "docs/a:b.md", "docs/control\u0001.md", "docs/cafe\u0301.md"]) assert.throws(() => safeRelative(value));
  assert.equal(safeRelative("docs/café.md"), "docs/café.md");
  assert.throws(() => safeRelative(`docs/${"é".repeat(128)}`));
  assert.equal(safeRelative(`docs/${"é".repeat(127)}`), `docs/${"é".repeat(127)}`);
  assert.equal(safeRelative("docs/guide.md"), "docs/guide.md");
});

test("checkout byte comparison permits only reversible text newlines", () => {
  assert.equal(checkoutEquivalentBytes(Buffer.from("alpha\nbeta\n"), Buffer.from("alpha\r\nbeta\r\n")), true);
  assert.equal(checkoutEquivalentBytes(Buffer.from("alpha\nbeta\n"), Buffer.from("alpha\nbeta changed\n")), false);
  assert.equal(checkoutEquivalentBytes(Buffer.from("alpha\nbeta\n"), Buffer.from("alpha\rbeta\n")), false);
  assert.equal(checkoutEquivalentBytes(Buffer.from([0xff, 0x00]), Buffer.from([0xff, 0x00])), true);
  assert.equal(checkoutEquivalentBytes(Buffer.from([0xff, 0x00]), Buffer.from([0xfe, 0x00])), false);
});

test("stale identity recovery matches the verifier grammar and ordering", () => {
  assert.deepEqual(recoverUnavailableIds("\uFEFF---\r\nid: 'TSK-101' # note\r\n", "docs/guide.md"), ["TSK-101"]);
  assert.deepEqual(recoverUnavailableIds('id: "TSK-101\'\n', "docs/guide.md"), []);
  assert.deepEqual(recoverUnavailableIds("id: CAP-001-002\n", "docs/guide.md"), []);
  assert.deepEqual(recoverUnavailableIds("id: TSK-200\nid: TSK-100\n", "docs/guide.md"), ["TSK-200"]);
  assert.deepEqual(recoverUnavailableIds("id: CAP-002\nid: CAP-001\n", "docs/capabilities.md"), ["CAP-001", "CAP-002"]);
  assert.deepEqual(recoverUnavailableIds("id: TSK-999\n", "tasks/TSK-123.md"), ["TSK-123"]);
});

test("producer evidence limits reject every verifier boundary at N plus one", () => {
  const page = {
    ids: Array(EVIDENCE_LIMITS.idsPerPage).fill("CAP-001"),
    unavailable_ids: Array(EVIDENCE_LIMITS.idsPerPage).fill("CAP-002"),
    relationships: Array(EVIDENCE_LIMITS.relationshipsPerPage).fill({}),
    backlinks: Array(EVIDENCE_LIMITS.backlinksPerPage).fill({}),
    snippets: Array(EVIDENCE_LIMITS.snippetsPerPage).fill({}),
  };
  assert.doesNotThrow(() => assertEvidencePageLimits(page));
  for (const field of ["ids", "unavailable_ids", "relationships", "backlinks", "snippets"]) {
    const over = { ...page, [field]: [...page[field], {}] };
    assert.throws(() => assertEvidencePageLimits(over), new RegExp(`${field} count exceeds`));
  }
  assert.doesNotThrow(() => assertEvidenceEnvelope(Array(EVIDENCE_LIMITS.pages), "{}"));
  assert.throws(() => assertEvidenceEnvelope(Array(EVIDENCE_LIMITS.pages + 1), "{}"), /page count exceeds/);
  assert.doesNotThrow(() => assertEvidenceEnvelope([], "x".repeat(EVIDENCE_LIMITS.manifestBytes)));
  assert.throws(() => assertEvidenceEnvelope([], "x".repeat(EVIDENCE_LIMITS.manifestBytes + 1)), /manifest exceeds/);
});

test("built page identity is case-sensitive", () => {
  const pages = [{ route: "records/EPC-001" }];
  assert.doesNotThrow(() => assertExpectedPageArtifacts(pages, [{ path: "dist/records/EPC-001/index.html" }]));
  assert.throws(() => assertExpectedPageArtifacts(pages, [{ path: "dist/records/epc-001/index.html" }]), /exact page route/);
});

// Stands in for Pagefind's script: like it, this one takes the language from the
// page and reads the index beside it through fetch.
const SEARCH_SCRIPT = `const base = import.meta.url.slice(0, -"pagefind.js".length);
export async function search(word) {
  const id = document.querySelector("html").getAttribute("lang") + "_page";
  const data = async () => JSON.parse((await (await fetch(base + "fragment/" + id + ".pf_fragment?ts=1")).text()).slice(12));
  return { results: (await data()).content.includes(word) ? [{ id, data }] : [] };
}
`;
const searchPage = (content) => `pagefind_dcd${JSON.stringify({ url: "/orient/product/", content })}`;

// The files of a site whose search works, and each way one of them can fail:
// `undefined` leaves the file out.
const SEARCH_FILES = {
  "pagefind.js": SEARCH_SCRIPT,
  "pagefind-entry.json": JSON.stringify({ version: "1.5.2", languages: { en: { hash: "en_1", wasm: "en", page_count: 1 }, tlh: { hash: "tlh_2", wasm: null, page_count: 1 } } }),
  "pagefind.en_1.pf_meta": "meta",
  "pagefind.tlh_2.pf_meta": "meta",
  "wasm.en.pagefind": "wasm",
  "wasm.unknown.pagefind": "wasm",
  "fragment/en_page.pf_fragment": searchPage("One fixture page."),
  "fragment/tlh_page.pf_fragment": searchPage("tlhIngan\u200BHol"),
};
const SEARCH_FAULTS = [
  ["pagefind-entry.json", undefined, /dist\/pagefind\/pagefind-entry\.json is missing, but search is on/],
  ["pagefind-entry.json", "", /pagefind-entry\.json is empty\. Run the build again/],
  ["pagefind-entry.json", "\n", /pagefind-entry\.json is empty/],
  ["pagefind-entry.json", "{", /is not valid JSON/],
  ["pagefind-entry.json", "null", /names no language/],
  ["pagefind-entry.json", JSON.stringify({ version: "1.5.2", languages: {} }), /names no language/],
  ["pagefind-entry.json", JSON.stringify({ version: "1.5.2", languages: { en: {} } }), /names no index for the language en/],
  ["pagefind-entry.json", JSON.stringify({ languages: { en: { hash: "en_1", wasm: "en" } } }), /names no version/],
  ["pagefind-entry.json", JSON.stringify({ version: " ", languages: { en: { hash: "en_1", wasm: "en" } } }), /names no version/],
  ...["pagefind.js", "pagefind.en_1.pf_meta", "pagefind.tlh_2.pf_meta", "wasm.en.pagefind", "wasm.unknown.pagefind"].flatMap((file) => [
    [file, undefined, new RegExp(`dist/pagefind/${file} is missing`)],
    [file, "", new RegExp(`dist/pagefind/${file} is empty`)],
  ]),
  // A script that is there and does not search.
  ["pagefind.js", "export {};", /dist\/pagefind\/pagefind\.js cannot search in the language en: it exports no search\. Run the build again/],
  ["pagefind.js", 'throw new Error("broken at the start");', /cannot search in the language en: broken at the start/],
  ["pagefind.js", 'export const search = async () => { throw new Error("broken in the search"); };', /cannot search in the language en: broken in the search/],
  ["pagefind.js", "export const search = async () => ({ results: [] });", /did not find the page of any of these words: fixture, One\./],
  ["pagefind.js", 'export const search = async () => ({ results: [{ id: "en_other", data: async () => ({ url: "/" }) }] });', /did not find the page of any/],
  ["pagefind.js", 'export const search = async () => ({ results: [{ id: "en_page", data: async () => ({}) }] });', /its result for "fixture" names no page/],
  ["pagefind.js", "export const search = () => new Promise(() => {});", /it ended without an answer/],
  ["pagefind.js", 'export const search = () => fetch("https://example.com/");', /it asked for https:\/\/example\.com\/, which is outside the index/],
  // A search that works in one language does not stand for another.
  ["pagefind.js", SEARCH_SCRIPT.replace('"_page"', '(document.querySelector("html").getAttribute("lang") === "tlh" ? "_none" : "_page")'), /cannot search in the language tlh/],
  ["fragment/tlh_page.pf_fragment", undefined, /names the language tlh, but no page of it holds a word/],
  ["fragment/en_page.pf_fragment", searchPage(" - "), /names the language en, but no page of it holds a word/],
  ["fragment/en_page.pf_fragment", "page", /fragment\/en_page\.pf_fragment is not a readable page of the index/],
];

async function writeSite(dist, searchFiles) {
  await rm(dist, treeRemoval);
  for (const page of ["", "orient/product"]) {
    await mkdir(path.join(dist, page), { recursive: true });
    await writeFile(path.join(dist, page, "index.html"), "<h1>Fixture</h1>");
  }
  for (const [file, text] of Object.entries(searchFiles)) {
    if (text === undefined) continue;
    const target = path.join(dist, "pagefind", file);
    await mkdir(path.dirname(target), { recursive: true });
    await writeFile(target, text);
  }
}

test("the build refuses a search index that would find nothing", async () => {
  const dist = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-index-"));
  try {
    const judge = async (searchFiles, search) => {
      await writeSite(dist, searchFiles);
      await assertSearchIndex(dist, await collectBuiltArtifacts(dist), search);
    };
    await judge(SEARCH_FILES, true);
    for (const [file, text, reason] of SEARCH_FAULTS) await assert.rejects(judge({ ...SEARCH_FILES, [file]: text }, true), reason);
    // The setting says that search is off, never the missing files.
    await assert.rejects(judge({}, true), /is missing, but search is on/);
    await judge({}, false);
    await assert.rejects(judge({}, undefined), /search setting must be true or false/);
  } finally { await rm(dist, treeRemoval); }
});

test("the search index check searches with the script Pagefind writes", async () => {
  const { close, createIndex } = await import("pagefind");
  const dist = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-trial-"));
  try {
    await writeSite(dist, {});
    const { index } = await createIndex();
    for (const [language, text] of [["en", "The lighthouse keeper writes a letter."], ["de", "Der Leuchtturm steht am Hafen."]]) {
      const added = await index.addHTMLFile({ url: `/${language}/`, content: `<html lang="${language}"><body><h1>Fixture</h1><p>${text}</p></body></html>` });
      assert.deepEqual(added.errors, []);
    }
    const folder = path.join(dist, "pagefind");
    assert.deepEqual((await index.writeFiles({ outputPath: folder })).errors, []);
    const judge = async () => assertSearchIndex(dist, await collectBuiltArtifacts(dist), true);
    await judge();
    const { languages } = JSON.parse(await readFile(path.join(folder, "pagefind-entry.json"), "utf8"));
    assert.deepEqual(Object.keys(languages).sort(), ["de", "en"]);
    // Pagefind's own script beside a damaged file, and then a script without a search.
    const wasm = path.join(folder, `wasm.${languages.en.wasm}.pagefind`);
    const whole = await readFile(wasm);
    await writeFile(wasm, "no program");
    await assert.rejects(judge(), /pagefind\.js cannot search in the language en: /);
    await writeFile(wasm, whole);
    await judge();
    await writeFile(path.join(folder, "pagefind.js"), "export {};");
    await assert.rejects(judge(), /it exports no search/);
  } finally {
    await close();
    await rm(dist, treeRemoval);
  }
});

test("npm run build ends with the search index check, by the site's setting", async () => {
  // The long name: Windows can give the temporary folder by its short one, and
  // the adapter takes a runtime under another name for a foreign one.
  const root = await realpath(await portalFixture());
  try {
    // The real workflow, adapter and last step. Only Astro is a stand-in: it
    // copies the site this test prepared, as a build with a faulty Pagefind.
    for (const item of [".gitignore", ".node-version", "astro.config.mjs", "package.json", "package-lock.json", "scripts", "src", "public", "tsconfig.json"]) await cp(path.join(starterRoot, item), path.join(root, item), { recursive: true });
    await writeFile(path.join(root, "docs/product.md"), "# Product\n");
    commitFixture(root, "add the runtime and a page");
    const modules = path.join(starterRoot, "node_modules");
    await mkdir(path.join(root, "node_modules/astro/bin"), { recursive: true });
    for (const name of await readdir(modules)) {
      if (name !== "astro" && !name.startsWith(".")) await symlink(path.join(modules, name), path.join(root, "node_modules", name), "junction");
    }
    await writeFile(path.join(root, "node_modules/astro/bin/astro.mjs"), `import { cp, rm } from "node:fs/promises";
await rm("dist", { recursive: true, force: true });
await cp("prepared", "dist", { recursive: true });
`);
    const command = JSON.parse(await readFile(path.join(starterRoot, "package.json"), "utf8")).scripts.build.split(" ");
    assert.equal(command.shift(), "node");
    const build = async (searchFiles) => {
      await writeSite(path.join(root, "prepared"), searchFiles);
      const result = spawnSync(process.execPath, command, { cwd: root, encoding: "utf8" });
      // On Windows a build keeps its lease, as it cannot see what its writers
      // left behind. This one has ended, so the next may start.
      if (process.platform === "win32") await rm(path.join(root, ".portal/workflow.lock"), treeRemoval);
      return result;
    };
    const refused = async (searchFiles, reason) => {
      const result = await build(searchFiles);
      assert.notEqual(result.status, 0, result.stdout);
      assert.match(result.stderr, reason);
    };
    const passes = async (searchFiles) => {
      const result = await build(searchFiles);
      assert.equal(result.status, 0, result.stderr);
    };
    await passes(SEARCH_FILES);
    await refused({}, /is missing, but search is on/);
    await refused({ ...SEARCH_FILES, "pagefind.en_1.pf_meta": "" }, /pagefind\.en_1\.pf_meta is empty/);
    await refused({ ...SEARCH_FILES, "wasm.en.pagefind": undefined }, /wasm\.en\.pagefind is missing/);
    await refused({ ...SEARCH_FILES, "pagefind.js": "export {};" }, /pagefind\.js cannot search in the language en: it exports no search/);
    const settings = path.join(root, "scripts/lib.mjs");
    const source = await readFile(settings, "utf8");
    assert(source.includes("export const SITE_SEARCH = true;"));
    await writeFile(settings, source.replace("export const SITE_SEARCH = true;", "export const SITE_SEARCH = false;"));
    commitFixture(root, "turn search off");
    await passes({});
  } finally { await rm(root, treeRemoval); }
});

test("Astro builds the search index by the setting the last step reads", async () => {
  const config = await readFile(path.join(starterRoot, "astro.config.mjs"), "utf8");
  assert.match(config, /^import \{ SITE_SEARCH, validatePortalConfig \} from "\.\/scripts\/lib\.mjs";$/m);
  assert.match(config, /^      pagefind: SITE_SEARCH,$/m);
});

test("browser evidence binds actual dist bytes and known source providers", () => {
  const claim = [{ path: "dist/index.html", sha256: "a".repeat(64) }];
  assert.doesNotThrow(() => assertArtifactClaims(claim, structuredClone(claim), "fixture"));
  assert.throws(() => assertArtifactClaims(claim, [{ ...claim[0], sha256: "b".repeat(64) }], "fixture"), /dist bytes/);
  const commit = "c".repeat(40);
  const source = "docs/Mixed Case + café.md";
  assert.equal(pinnedSourceUrl("https://github.com/acme/repo.git", commit, source), `https://github.com/acme/repo/blob/${commit}/docs/Mixed%20Case%20%2B%20caf%C3%A9.md`);
  assert.equal(pinnedSourceUrl("https://gitlab.com/acme/repo", commit, source), `https://gitlab.com/acme/repo/-/blob/${commit}/docs/Mixed%20Case%20%2B%20caf%C3%A9.md`);
  assert.equal(pinnedSourceUrl("https://bitbucket.org/acme/repo", commit, source), `https://bitbucket.org/acme/repo/src/${commit}/docs/Mixed%20Case%20%2B%20caf%C3%A9.md`);
  const directory = "docs/Mixed Case + café";
  assert.equal(pinnedSourceUrl("https://github.com/acme/repo.git", commit, directory, "directory"), `https://github.com/acme/repo/tree/${commit}/docs/Mixed%20Case%20%2B%20caf%C3%A9`);
  assert.equal(pinnedSourceUrl("https://gitlab.com/acme/repo", commit, directory, "directory"), `https://gitlab.com/acme/repo/-/tree/${commit}/docs/Mixed%20Case%20%2B%20caf%C3%A9`);
  assert.equal(pinnedSourceUrl("https://bitbucket.org/acme/repo", commit, directory, "directory"), `https://bitbucket.org/acme/repo/src/${commit}/docs/Mixed%20Case%20%2B%20caf%C3%A9/`);
  assert.equal(pinnedSourceUrl("https://git.example.com/acme/repo", commit, source), null);
  assert.equal(pinnedSourceUrl("https://git.example.com/acme/repo", commit, directory, "directory"), null);
  assert.throws(() => pinnedSourceUrl("https://github.com/acme/repo", commit, source, "archive"), /unsupported repository source target/);
});

test("browser surface discovery scans beyond the first 64 pages", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-browser-surfaces-"));
  try {
    const pages = [];
    for (let index = 0; index < 70; index += 1) {
      const relative = `generated/page-${index}.md`;
      const text = index === 66 || index === 67 ? "# Page\n\n<div class=\"portal-altitude-tabs\" role=\"tablist\"></div>\n" : index === 68 ? "# Page\n\n## Deep target\n" : index === 69 ? "# Page\n\n<span class=\"portal-id-preview\">CAP-001</span>\n" : "# Page\n";
      await mkdir(path.dirname(path.join(root, relative)), { recursive: true });
      await writeFile(path.join(root, relative), text);
      pages.push({ stale: false, route: `reference/page-${index}`, output_markdown: relative, output_markdown_sha256: sha256(text) });
    }
    assert.deepEqual(await discoverSurfaceRoutes(pages, root), {
      deepLink: "reference/page-68",
      strictPreview: "reference/page-69",
    });
    pages[69].output_markdown_sha256 = "0".repeat(64);
    await assert.rejects(discoverSurfaceRoutes(pages, root), /hash mismatch/);
  } finally { await rm(root, treeRemoval); }
});

test("browser diagnostics ignore only navigation-cancelled local loads", () => {
  const paired = meaningfulRuntimeDiagnostics({
    console: [],
    page: ["TypeError: Importing a module script failed."],
    request: ["GET http://127.0.0.1/_astro/ui.js: cancelled", "GET http://127.0.0.1/favicon.svg: NS_BINDING_ABORTED"],
    remote: [],
  });
  assert.deepEqual(paired, { console: [], page: [], request: [], remote: [] });
  const material = meaningfulRuntimeDiagnostics({
    console: ["application failure"],
    page: ["TypeError: Importing a module script failed."],
    request: ["GET http://127.0.0.1/_astro/ui.js: connection reset"],
    remote: ["https://example.com/tracker"],
  });
  assert.equal(material.page.length, 1);
  assert.equal(material.request.length, 1);
  assert.equal(material.console.length, 1);
  assert.equal(material.remote.length, 1);
});

test("Astro preserves the explicit canonical route in output and links", { skip: process.platform === "win32", timeout: 120_000 }, async () => {
  const root = await selfContainedPortalFixture();
  try {
    const name = "Mixed Case + café.md";
    await writeFile(path.join(root, "docs", name), "# Exact route\n\n## Deep target\n\n[Jump](#deep-target)\n");
    const configPath = path.join(root, "portal.config.json");
    const config = JSON.parse(await readFile(configPath, "utf8"));
    config.base = "/guide/";
    await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
    commitFixture(root, "add exact route source");
    runLocalAdapter(root);
    buildFixture(root);
    const route = "reference/Mixed Case + café";
    assert.equal((await readFile(path.join(root, `src/content/docs/${route}.md`), "utf8")).split("\n").includes(`slug: ${JSON.stringify(route)}`), true);
    assert.match(await readFile(path.join(root, "public/llms.txt"), "utf8"), /\.\/markdown\/reference\/Mixed%20Case%20%2B%20caf%C3%A9\.md/);
    const referenceHtml = await readFile(path.join(root, "dist/reference/index.html"), "utf8");
    assert.match(referenceHtml, /href="\/guide\/reference\/Mixed%20Case%20%2B%20caf%C3%A9\/"/);
    assert.match(referenceHtml, /href="\/guide\/favicon\.svg"/);
    assert.doesNotMatch(referenceHtml, /href="\/guide\/guide\/favicon\.svg"/);
    const routeHtml = await readFile(path.join(root, `dist/${route}/index.html`), "utf8");
    assert.match(routeHtml, /data-codeflow-search-root="reference\/Mixed Case \+ café"/);
    assert.match(routeHtml, /id="deep-target"/);
    assert.match(routeHtml, /href="#deep-target"/);
  } finally { await rm(root, treeRemoval); }
});

test("the rendered sidebar keeps the landing order when pages nest", { skip: process.platform === "win32", timeout: 120_000 }, async () => {
  const root = await selfContainedPortalFixture();
  try {
    const configPath = path.join(root, "portal.config.json");
    const config = JSON.parse(await readFile(configPath, "utf8"));
    config.layers[0] = { id: "orient", label: "Orient", description: "Orientation", paths: ["docs/product.md", "docs/topics.md", "docs/adoption.md"], prefixes: ["docs/topics"] };
    await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
    await mkdir(path.join(root, "docs/topics"));
    await writeFile(path.join(root, "docs/product.md"), "# Product\n\nFirst.\n");
    await writeFile(path.join(root, "docs/topics.md"), "# Topics\n\nA parent page.\n");
    await writeFile(path.join(root, "docs/topics/one.md"), "# One\n\nNested beneath Topics.\n");
    await writeFile(path.join(root, "docs/adoption.md"), "# Adoption\n\nConfigured after the parent.\n");
    commitFixture(root, "add a parent page with a nested page between configured pages");
    runLocalAdapter(root);
    buildFixture(root);
    const landing = await readFile(path.join(root, "src/content/docs/orient/index.md"), "utf8");
    assert.deepEqual([...landing.matchAll(/<span class="t">([^<]+)<\/span>/g)].map((match) => match[1]), ["Product", "Topics", "One", "Adoption"]);
    const html = await readFile(path.join(root, "dist/orient/index.html"), "utf8");
    const start = html.indexOf('<nav aria-label="Guide pages"');
    assert.notEqual(start, -1);
    const sidebar = html.slice(start, html.indexOf("</nav>", start));
    const routes = [...new Set([...sidebar.matchAll(/href="(\/orient\/[^"]*)"/g)].map((match) => match[1]))];
    assert.deepEqual(routes, ["/orient/", "/orient/product/", "/orient/topics/", "/orient/topics/one/", "/orient/adoption/"]);
  } finally { await rm(root, treeRemoval); }
});

test("tool output roots never traverse external symlinks", { skip: process.platform === "win32" }, async () => {
  const { symlink } = await import("node:fs/promises");
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-output-root-"));
  const outside = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-output-canary-"));
  try {
    const sentinel = path.join(outside, "sentinel.txt");
    await writeFile(sentinel, "must survive\n");
    await symlink(outside, path.join(root, "dist"));
    await assert.rejects(assertToolOutputRoots(root, ["dist", ".astro", "node_modules/.astro", "node_modules/.vite"]), /symlink refused/);
    assert.equal(await readFile(sentinel, "utf8"), "must survive\n");
    await rm(path.join(root, "dist"));
    await mkdir(path.join(root, "dist"));
    await assertToolOutputRoots(root, ["dist", ".astro", "node_modules/.astro", "node_modules/.vite"]);
    assert.equal(await readFile(sentinel, "utf8"), "must survive\n");
  } finally {
    await rm(root, treeRemoval);
    await rm(outside, treeRemoval);
  }
});

test("attribute-breaking base paths fail before generated output", async () => {
  for (const base of ["/\"><script>alert(1)</script><a href=\"/", "/\" autofocus onfocus=\"alert(1)\" x=\"/"]) {
    const root = await portalFixture();
    try {
      const configPath = path.join(root, "portal.config.json");
      const config = JSON.parse(await readFile(configPath, "utf8"));
      config.base = base;
      await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
      commitFixture(root, "add hostile base path");
      const result = runAdapter(root, false);
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, /base:/);
      await assert.rejects(readFile(path.join(root, "src/content/docs/index.md")), /ENOENT/);
    } finally { await rm(root, treeRemoval); }
  }
});

test("Astro independently rejects remote and encoded base paths", { timeout: 120_000 }, async () => {
  for (const base of ["//attacker.invalid/", "/%2e/", "/%252e/", "/\" onfocus=\"alert(1)\"/"]) {
    const root = await selfContainedPortalFixture();
    try {
      const configPath = path.join(root, "portal.config.json");
      const config = JSON.parse(await readFile(configPath, "utf8"));
      config.base = base;
      await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
      const result = buildFixture(root, false);
      assert.notEqual(result.status, 0, base);
      assert.match(`${result.stderr}\n${result.stdout}`, /base:/, base);
    } finally { await rm(root, treeRemoval); }
  }
});

test("repository URLs and bounded page metadata use the portable contract", () => {
  for (const value of ["https://github.com/example/repository", "https://xn--bcher-kva.example/repo", "https://127.0.0.1:8443/repo", "https://[2001:db8::1]:443/repo"]) assert.equal(validRepositoryUrl(value), true, value);
  for (const value of ["http://example.com/repo", "https://user:secret@example.com/repo", "https://bücher.example/repo", "https://bad_host.example/repo", "https://example.com:/repo", "https://[2001:db8::1/repo", "https://example.com/repo?token=x"]) assert.equal(validRepositoryUrl(value), false, value);
  assert.equal(validatePageMetadata({ title: "Title", status: "planned" }, "docs/page.md").title, "Title");
  assert.throws(() => validatePageMetadata({ title: "" }, "docs/page.md"), /title is invalid/);
  assert.throws(() => validatePageMetadata({ status: 1 }, "docs/page.md"), /status is invalid/);
});

test("derived titles use the same UTF-16 boundary as declared titles", () => {
  const astral = "🚀";
  assert.equal(titleFor({}, `# ${"a".repeat(254)}${astral}\n`, "docs/page.md").length, 256);
  assert.throws(() => titleFor({}, `# ${"a".repeat(255)}${astral}\n`, "docs/page.md"), /derived title is invalid/);
  assert.equal(titleFor({}, "Body only\n", `docs/${"a".repeat(256)}.md`).length, 256);
  assert.throws(() => titleFor({}, "Body only\n", `docs/${"a".repeat(257)}.md`), /derived title is invalid/);
});

test("the adapter accepts 256-unit derived titles and stubs 257-unit titles", async () => {
  const root = await portalFixture();
  try {
    const source = path.join(root, "docs/page.md");
    await writeFile(source, `# ${"a".repeat(254)}🚀\n`);
    commitFixture(root, "add bounded derived title");
    runAdapter(root);
    let page = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8")).pages[0];
    assert.equal(page.stale, false);
    assert.equal(page.title.length, 256);

    await writeFile(source, `# ${"a".repeat(255)}🚀\n`);
    commitFixture(root, "exceed derived title boundary");
    runAdapter(root);
    page = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8")).pages[0];
    assert.equal(page.stale, true);
    assert.match(page.stale_reason, /derived title is invalid/);
  } finally { await rm(root, treeRemoval); }
});

test("shared authority contract is enforced by the JavaScript producer", async () => {
  const fixture = JSON.parse(await readFile(new URL("./fixtures/authority-contract.json", import.meta.url), "utf8"));
  for (const value of fixture.repository_urls.accepted) assert.equal(validRepositoryUrl(value), true, value);
  for (const value of fixture.repository_urls.rejected) assert.equal(validRepositoryUrl(value), false, value);
  const baseConfig = { schema_version: 1, title: "Guide", description: "Repository guide", theme: "signal", repository_url: null, repository_root: "..", release_version: null, primitive_tokens: null, source_roots: ["docs"], exclude: [], layers: [
    { id: "orient", label: "Orient", description: "Start", paths: ["docs/product.md"] },
    { id: "system", label: "System", description: "Architecture", prefixes: ["docs/decisions"] },
    { id: "reference", label: "Reference", description: "Other", fallback: true },
  ], base: "/" };
  for (const value of fixture.release_versions.accepted) assert.doesNotThrow(() => validatePortalConfig({ ...baseConfig, release_version: value }), value);
  for (const value of fixture.release_versions.rejected) assert.throws(() => validatePortalConfig({ ...baseConfig, release_version: value }), /release_version/, value);
  for (const value of fixture.portal_bases.accepted) assert.equal(validateBase(value), value);
  for (const value of fixture.portal_bases.rejected) assert.throws(() => validateBase(value), /base/, value);
  for (const value of fixture.page_titles.accepted) assert.doesNotThrow(() => validatePageMetadata({ title: value }, "fixture.md"), value);
  for (const value of fixture.page_titles.rejected) assert.throws(() => validatePageMetadata({ title: value }, "fixture.md"), /title/, value);
  for (const value of fixture.page_statuses.accepted) assert.doesNotThrow(() => validatePageMetadata({ status: value }, "fixture.md"), value);
  for (const value of fixture.page_statuses.rejected) assert.throws(() => validatePageMetadata({ status: value }, "fixture.md"), /status/, value);
  for (const item of fixture.frontmatter.accepted) {
    const { frontmatter } = parseMarkdown(`---\n${item.yaml}\n---\n`, item.source_path);
    assert.deepEqual(collectPageIds(frontmatter, "", item.source_path), item.ids);
    assert.deepEqual(extractPageRelationships(frontmatter, "", item.source_path).map(({ type, target }) => [type, target]), item.relationships);
  }
  for (const item of fixture.frontmatter.rejected) {
    assert.throws(() => {
      const { frontmatter } = parseMarkdown(`---\n${item.yaml}\n---\n`, "project-management/tasks/TSK-101.md");
      collectPageIds(frontmatter, "", "project-management/tasks/TSK-101.md");
      extractPageRelationships(frontmatter, "", "project-management/tasks/TSK-101.md");
    }, item.error === "duplicate_key" ? /unique|duplicate/i : new RegExp(item.error, "i"));
  }
});

test("explicit record authority fails closed while absent ids may be inferred", () => {
  assert.deepEqual(collectPageIds({}, "", "project-management/tasks/TSK-101.md"), ["TSK-101"]);
  assert.throws(() => collectPageIds({ id: "bad" }, "", "project-management/tasks/TSK-101.md"), /declared id is invalid/);
  assert.throws(() => extractPageRelationships({ depends_on: ["TSK-102", 7] }, "", "project-management/tasks/TSK-101.md"), /relationship is invalid/);
  assert.throws(() => extractPageRelationships({ depends_on: "not-an-id" }, "", "project-management/tasks/TSK-101.md"), /relationship is invalid/);
  assert.deepEqual(extractPageRelationships({ depends_on: "TSK-102", related: ["ADR-0001"] }, "", "project-management/tasks/TSK-101.md").map(({ type, target }) => [type, target]), [["depends_on", "TSK-102"], ["related", "ADR-0001"]]);
});

test("every depends_on form validate accepts is one depends-on relationship to its id", () => {
  const source = "project-management/tasks/TSK-101.md";
  const pairs = (frontmatter) => extractPageRelationships(frontmatter, "", source).map(({ type, target }) => [type, target]);
  assert.deepEqual(pairs({ id: "TSK-101", depends_on: ["TSK-100"] }), [["depends_on", "TSK-100"]]);
  assert.deepEqual(pairs({ id: "TSK-101", depends_on: [{ id: "TSK-100", kind: "research", pin: "0123abcd" }] }), [["depends_on", "TSK-100"]]);
  assert.deepEqual(pairs({ id: "TSK-101", depends_on: [{ id: "TSK-100", kind: "decision" }] }), [["depends_on", "TSK-100"]]);
  assert.deepEqual(pairs({ id: "TSK-101", dependencies: ["TSK-100"] }), [["depends_on", "TSK-100"]]);
  for (const entry of [{ kind: "research" }, { id: "not-an-id", kind: "decision" }, { id: 7 }, null]) {
    assert.throws(() => pairs({ id: "TSK-101", depends_on: [entry] }), /depends_on relationship is invalid/, JSON.stringify(entry));
  }
  assert.throws(() => pairs({ id: "TSK-101", depends_on: ["TSK-100"], dependencies: ["TSK-100"] }), /keep only depends_on/);
  // A task depends only on tasks, in either form, as validate --docs requires.
  for (const entry of [{ id: "CAP-100", kind: "research" }, "CAP-100"]) {
    assert.throws(() => pairs({ id: "TSK-101", depends_on: [entry] }), /depends_on relationship is invalid/, JSON.stringify(entry));
  }
  assert.throws(() => pairs({ id: "TSK-101", dependencies: ["SPC-100"] }), /dependencies relationship is invalid/);
  assert.deepEqual(pairs({ id: "SPC-102", depends_on: [{ id: "SPC-100", kind: "research" }] }), [["depends_on", "SPC-100"]]);
  // `dependencies` is a task-record key; any other page keeps its own meaning for it.
  assert.deepEqual(pairs({ id: "SPC-101", dependencies: ["serde"] }), []);
  assert.deepEqual(extractPageRelationships({ title: "Guide", dependencies: ["serde"] }, "", "docs/guide.md"), []);
  const capabilityBlock = "```yaml\nid: CAP-101\ndepends_on: [{id: CAP-100}]\n```\n";
  assert.throws(() => extractPageRelationships({}, capabilityBlock, "docs/capabilities.md"), /depends_on relationship is invalid/);
});

test("the adapter builds a page whose dependencies use the object or legacy form", async () => {
  const root = await portalFixture();
  try {
    await writeFile(path.join(root, "docs/findings.md"), "---\nid: TSK-100\ntitle: Findings\n---\n\n# Findings\n\nThe findings.\n");
    await writeFile(path.join(root, "docs/consumer.md"), "---\nid: TSK-101\ntitle: Consumer\ndepends_on: [{id: TSK-100, kind: research, pin: \"0123abcd\"}]\n---\n\n# Consumer\n\nReads the findings.\n");
    await writeFile(path.join(root, "docs/legacy.md"), "---\nid: TSK-102\ntitle: Legacy\ndependencies: [TSK-100]\n---\n\n# Legacy\n\nAn older record.\n");
    commitFixture(root, "add dependency forms");
    runAdapter(root);
    const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    for (const [sourcePath, id] of [["docs/consumer.md", "TSK-101"], ["docs/legacy.md", "TSK-102"]]) {
      const page = evidence.pages.find((item) => item.source_path === sourcePath);
      assert.equal(page.stale, false, sourcePath);
      assert.deepEqual(page.relationships.map(({ type, target, source_id }) => [type, target, source_id]), [["depends_on", "TSK-100", id]], sourcePath);
    }
    const consumer = await readFile(path.join(root, "src/content/docs/reference/consumer.md"), "utf8");
    assert.match(consumer, /Reads the findings/);
    assert.doesNotMatch(consumer, /Source unavailable/);
  } finally { await rm(root, treeRemoval); }
});

test("ids order by number past 999 in record pages, routes and sources", () => {
  const ids = ["TSK-10000", "TSK-1000", "TSK-999", "TSK-100"];
  assert.deepEqual([...ids].sort(compareDeterministicText), ["TSK-100", "TSK-1000", "TSK-10000", "TSK-999"]);
  assert.deepEqual([...ids].sort(compareIdAwareText), ["TSK-100", "TSK-999", "TSK-1000", "TSK-10000"]);
  assert.deepEqual(["tsk-1000-001", "tsk-051-010", "tsk-051-008", "tsk-051"].sort(compareIdAwareText), ["tsk-051", "tsk-051-008", "tsk-051-010", "tsk-1000-001"]);
  assert.deepEqual(["ADR-10000", "ADR-9999", "CAP-1000", "CAP-999"].sort(compareIdAwareText), ["ADR-9999", "ADR-10000", "CAP-999", "CAP-1000"]);
  // Routes and source paths that carry an id order by it; other text keeps code unit order.
  assert.deepEqual(["records/tasks/TSK-1000", "records/tasks/TSK-999"].sort(compareIdAwareText), ["records/tasks/TSK-999", "records/tasks/TSK-1000"]);
  assert.deepEqual(["docs/guide-10.md", "docs/guide-2.md"].sort(compareIdAwareText), ["docs/guide-10.md", "docs/guide-2.md"]);
  // Runs longer than 9,999 digits still order by number.
  const nines = `TSK-${"9".repeat(9999)}`;
  const tenThousandDigits = `TSK-1${"0".repeat(9999)}`;
  assert.equal(compareIdAwareText(nines, tenThousandDigits), -1);
  assert.equal(compareIdAwareText(tenThousandDigits, nines), 1);
  assert.equal(compareIdAwareText(`TSK-${"9".repeat(99999)}`, `TSK-1${"0".repeat(99999)}`), -1);
  const backlink = (id) => ({ type: "depends_on", source_route: `records/tasks/${id}`, source_id: id, target: "TSK-001" });
  assert.deepEqual([backlink("TSK-1000"), backlink("TSK-999")].sort(compareBacklinks).map((item) => item.source_id), ["TSK-999", "TSK-1000"]);
  assert.equal(compareIdAwareText("TSK-001", "TSK-001"), 0);
  assert.notEqual(compareIdAwareText("TSK-01", "TSK-001"), 0);
  const pointer = { id_prefix: "TSK", folder: "project-management/tasks" };
  const files = new Map(ids.map((id) => [`project-management/tasks/${id}.md`, {}]));
  assert.deepEqual(recordFilesFor(pointer, files).map((record) => record.id), ["TSK-100", "TSK-999", "TSK-1000", "TSK-10000"]);
});

test("evidence ordering is explicit and independent of the process locale", () => {
  const values = ["ä", "z", "a", "Z"];
  assert.deepEqual([...values].sort(compareDeterministicText), ["Z", "a", "z", "ä"]);
  const program = `import { compareDeterministicText } from ${JSON.stringify(libUrl)}; console.log(JSON.stringify(${JSON.stringify(values)}.sort(compareDeterministicText)));`;
  const outputs = ["en_US.UTF-8", "sv_SE.UTF-8"].map((locale) => spawnSync(process.execPath, ["--input-type=module", "--eval", program], {
    encoding: "utf8", env: { ...process.env, LANG: locale, LC_ALL: locale },
  }));
  for (const result of outputs) assert.equal(result.status, 0, result.stderr);
  assert.equal(outputs[0].stdout, outputs[1].stdout);
});

test("bounded reads refuse oversized, growing, swapped, and symlinked files", async () => {
  const { appendFile, rename, symlink } = await import("node:fs/promises");
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-bounded-read-"));
  try {
    const target = path.join(root, "target.txt");
    const link = path.join(root, "link.txt");
    await writeFile(target, "12345");
    await assert.rejects(readBoundedRegularFile(target, 4, "fixture"), /exceeds/);
    if (process.platform !== "win32") {
      await symlink(target, link);
      await assert.rejects(readBoundedRegularFile(link, 10, "fixture"), /ELOOP|stable regular file/);
    }
    assert.equal((await readBoundedRegularFile(target, 5, "fixture")).toString(), "12345");

    await assert.rejects(readBoundedRegularFile(target, 10, "fixture", {
      afterOpen: () => appendFile(target, "67890"),
    }), /changed while|exceeds/);
    await writeFile(target, "stable");
    await assert.rejects(readBoundedRegularFile(target, 10, "fixture", {
      afterOpen: async () => {
        await rename(target, `${target}.old`);
        await writeFile(target, "replacement");
      },
    }), /changed while/);
  } finally { await rm(root, treeRemoval); }
});

test("unsafe Markdown schemes fail in the AST rewrite and amendments are structural", () => {
  const options = { sourcePath: "docs/guide.md", sourceRoutes: new Map(), base: "/", strictTargets: new Map(), mediaReferences: new Map() };
  for (const value of ["[x](javascript:alert(1))", "[x](data:text/html,x)", "[x](file:///tmp/x)", "[x](vbscript:msgbox(1))", "[x](javascript&colon;alert(1))"]) {
    assert.throws(() => rewriteRepositoryMarkdown(value, options), /unsafe Markdown URL scheme|unsupported Markdown URL/);
  }
  assert.doesNotThrow(() => rewriteRepositoryMarkdown("`[x](javascript:alert(1))`\n```md\n[x](data:x)\n```", options));
  assert.deepEqual(amendmentHeadings("## Update 2026-08-01\n\nUpdate 2026-08-02 in prose.\n```md\n## Correction 2026-08-03\n```"), ["Update 2026-08-01"]);
});

test("frontmatter parsing is strict and deterministic", () => {
  assert.deepEqual(parseMarkdown("---\ntitle: Guide\n---\nBody", "guide.md"), { frontmatter: { title: "Guide" }, body: "Body" });
  assert.throws(() => parseMarkdown("---\ntitle: Guide", "guide.md"), /unclosed/);
  assert.deepEqual(parseMarkdown("\uFEFF---\r\nid: TSK-101\r\n---\r\nBody\r\n", "guide.md"), { frontmatter: { id: "TSK-101" }, body: "Body\n" });
  assert.equal(sha256("same"), sha256("same"));
});

test("the AST rewrite escapes raw HTML while preserving code and GFM", () => {
  const source = "<!-- editorial note -->\n<script>x</script>\n\nInline `<tag>&` remains code.\n\n## ADR-0048 outcome\n\n```html\n<div>example</div>\n```\n\nAfter the fence.";
  const targets = new Map([["ADR-0048", { route: "/system/decision/", title: "Decision", source_path: "docs/decision.md", status: "accepted", stale: false }]]);
  const rendered = rewriteRepositoryMarkdown(source, { sourcePath: "docs/guide.md", sourceRoutes: new Map(), base: "/", strictTargets: targets, mediaReferences: new Map() });
  assert.doesNotMatch(rendered, /editorial note/);
  assert.match(rendered, /&lt;script&gt;/);
  assert.match(rendered, /`<tag>&`/);
  assert.match(rendered, /<div>example<\/div>/);
  assert.match(rendered, /\n\n## <a href="\/system\/decision\/">ADR-0048<\/a> outcome/);
  assert.match(rendered, /```\n\nAfter the fence\./);
});

test("cf-stage fences render token-driven figures and fail closed", () => {
  const source = "```cf-stage\npolicy | one source @accent\n->\nhooks | five shims\nguards | in-session\n->\nprotected | human-merged @positive\ncaption: planes read one source\n```";
  const rendered = renderStageFences(source, "docs/x.md");
  assert.match(rendered, /<figure class="portal-stage"><div class="portal-stage-flow">/);
  assert.match(rendered, /<li class="portal-stage-node" data-role="accent"><span class="k">policy<\/span><span class="s">one source<\/span><\/li>/);
  assert.match(rendered, /<li class="portal-stage-node" data-role="neutral"><span class="k">hooks<\/span>/);
  assert.equal(rendered.split("portal-stage-arrow").length - 1, 2);
  assert.match(rendered, /<figcaption>planes read one source<\/figcaption>/);
  const hostile = renderStageFences("```cf-stage\n<b>x</b> | <i onclick=\"y\">z</i>\n->\nB\n```");
  assert.doesNotMatch(hostile, /<b>|<i onclick/);
  assert.match(hostile, /&lt;b&gt;x&lt;\/b&gt;/);
  const ascii = "```text\nA -> B\n```";
  assert.equal(renderStageFences(ascii), ascii);
  assert.throws(() => renderStageFences("```cf-stage\nonly one stage\n```"), /at least two/);
  assert.throws(() => renderStageFences("```cf-stage\nA @nope\n->\nB\n```"), /unknown node role/);
  assert.throws(() => renderStageFences("```cf-stage\nA\n->\n```"), /final stage/);
  assert.throws(() => renderStageFences("```cf-stage\nA\n->\nB\ncaption: x\ncaption: y\n```"), /one caption/);
  assert.throws(() => renderStageFences(`\`\`\`cf-stage\n${"N\n".repeat(6)}->\nB\n\`\`\``), /node count per stage/);
});

test("a leading H1 that repeats the page title renders once", () => {
  assert.equal(stripLeadingTitleHeading("# Guide\n\nBody.", "Guide"), "Body.");
  assert.equal(stripLeadingTitleHeading("# ADR-0053 — Guide\n\nBody.", "Guide"), "Body.");
  assert.equal(stripLeadingTitleHeading("# ADR-0053 — Guide\n\nBody.", "ADR-0053 — Guide"), "Body.");
  assert.equal(stripLeadingTitleHeading("# TSK-002-001: Guide\n\nBody.", "Guide"), "Body.");
  assert.equal(stripLeadingTitleHeading("# ADR-0056 — high primary effort with bounded workers\n\nBody.", "High primary effort with bounded workers"), "Body.");
  assert.equal(stripLeadingTitleHeading("# guide\n\nBody.", "Guide"), "Body.");
  assert.equal(stripLeadingTitleHeading("# Guide\n\nBody.", "guide"), "Body.");
  for (const heading of ["ApI guide", "API Guide", "ADR-0053 — Something else", "NOTE-001 — API guide"]) {
    const source = `# ${heading}\n\nBody.`;
    assert.equal(stripLeadingTitleHeading(source, "API guide"), source);
  }
  assert.equal(stripLeadingTitleHeading("## Guide\n\nBody.", "Guide"), "## Guide\n\nBody.");
  assert.equal(stripLeadingTitleHeading("# Introduction to Guide\n\nBody.", "Guide"), "# Introduction to Guide\n\nBody.");
  assert.equal(stripLeadingTitleHeading("# Other\n\nBody.", "Guide"), "# Other\n\nBody.");
  assert.equal(stripLeadingTitleHeading("Intro first.\n\n# Guide", "Guide"), "Intro first.\n\n# Guide");
});

test("altitude sections become a tablist with one panel per layer", () => {
  const source = "Intro prose.\n\n## Concept\n\nClaim.\n\n## Architecture\n\n```text\nA -> B\n```\n\n## Technical\n\n| Claim | State |\n|---|---|\n| x | pass |\n\n## Appendix\n\nUnwrapped tail.";
  const rendered = decorateAltitude(source);
  assert.match(rendered, /<div class="portal-altitude-tabs" role="tablist" aria-label="Altitude">\n<button type="button" role="tab" id="portal-tab-concept" aria-controls="portal-panel-concept" aria-selected="true" data-anchor="concept">Concept<\/button>\n<button type="button" role="tab" id="portal-tab-architecture" aria-controls="portal-panel-architecture" aria-selected="false" tabindex="-1" data-anchor="architecture">Architecture<\/button>/);
  assert.match(rendered, /<section class="portal-altitude" role="tabpanel" id="portal-panel-concept" aria-labelledby="portal-tab-concept" data-altitude="concept">\n\n## Concept/);
  assert.match(rendered, /<\/section>\n\n<section class="portal-altitude" role="tabpanel" id="portal-panel-architecture" aria-labelledby="portal-tab-architecture" data-altitude="architecture">\n\n## Architecture/);
  assert.match(rendered, /<\/section>\n\n## Appendix\n\nUnwrapped tail\./);
  assert.equal(rendered.split("<section ").length - 1, rendered.split("</section>").length - 1);
  assert.equal(rendered.split('role="tab"').length - 1, 3);
  // A second, differently shaped source page becomes a tablist the same way —
  // the grammar is corpus-wide, never a single hero page.
  const second = decorateAltitude("# Subsystem\n\nLead.\n\n## Concept\n\nOne claim.\n\n```cf-stage\nA | in @accent\n->\nB | out\n```\n\n## Technical\n\n- evidence");
  assert.match(second, /<div class="portal-altitude-tabs" role="tablist"/);
  assert.equal(second.split('role="tabpanel"').length - 1, 2);
  assert.match(second, /<section class="portal-altitude" role="tabpanel" id="portal-panel-technical"/);
});

test("altitude decoration passes non-conforming and ambiguous sources through", () => {
  for (const source of ["## Concept\n\nOnly one layer.", "## Concept\n\nx\n\n## Concept\n\ny\n\n## Technical\n\nz", "Prose without layers.\n\n## Usage\n\nx"]) {
    assert.equal(decorateAltitude(source), source);
  }
  const nested = decorateAltitude("# Concept\n\n### Concept\n\n## Concept\n\nx\n\n## Technical\n\ny");
  assert.match(nested, /data-anchor="concept-2">Concept<\/button>/);
});

test("the AST rewrite permits external links but refuses remote images and ambiguous references", () => {
  const options = { sourcePath: "docs/guide.md", sourceRoutes: new Map(), base: "/", strictTargets: new Map(), mediaReferences: new Map() };
  assert.match(rewriteRepositoryMarkdown("[Site](https://example.com) and [mail](mailto:test@example.com)", options), /https:\/\/example\.com/);
  assert.throws(() => rewriteRepositoryMarkdown("![Remote](https://example.com/image.png)", options), /remote images/);
  assert.throws(() => rewriteRepositoryMarkdown("[Link][same]\n\n![Image][same]\n\n[same]: asset.png", options), /both a link and an image/);
  assert.match(rewriteRepositoryMarkdown("[unused]: asset.png", options), /\[unused\]: asset\.png/);
  assert.throws(() => rewriteRepositoryMarkdown("[Binary](secret.key)", options), /unsupported local media type/);
  const mediaReferences = new Map();
  assert.match(rewriteRepositoryMarkdown("![Local](<media/Mixed Case + café.png>)", {
    ...options, base: "/guide/", mediaReferences,
  }), /\/guide\/media\/[a-f0-9]{16}-Mixed%20Case%20%2B%20caf%C3%A9\.png/);
  assert.equal(mediaReferences.get("docs/media/Mixed Case + café.png")?.endsWith("-Mixed Case + café.png"), true);
});

test("committed directory links use exact inventory ancestors and remain link-only", () => {
  const repositoryFiles = new Map([
    ["docs/guide.md", { mode: "100644", type: "blob" }],
    ["system/skills/Mixed Case + café/SKILL.md", { mode: "100644", type: "blob" }],
    ["system/linked-skill", { mode: "120000", type: "blob" }],
    ["vendor/submodule", { mode: "160000", type: "commit" }],
  ]);
  const repositoryDirectories = committedDirectoryPaths(repositoryFiles);
  assert.equal(repositoryDirectories.has("system/skills/Mixed Case + café"), true);
  assert.equal(repositoryDirectories.has("system/linked-skill"), false);
  assert.equal(repositoryDirectories.has("vendor/submodule"), false);
  const calls = [];
  const options = {
    sourcePath: "docs/guide.md",
    sourceRoutes: new Map(),
    repositoryFiles,
    repositoryDirectories,
    pinnedSourceUrl: (sourcePath, target) => {
      calls.push([sourcePath, target]);
      return pinnedSourceUrl("https://github.com/example/repository", "a".repeat(40), sourcePath, target);
    },
    commit: "a".repeat(40),
    base: "/",
    strictTargets: new Map(),
    mediaReferences: new Map(),
  };
  const rendered = rewriteRepositoryMarkdown("[slash](../system/skills/Mixed%20Case%20%2B%20caf%C3%A9/?plain=1#readme) [plain](../system/skills/Mixed%20Case%20%2B%20caf%C3%A9)", options);
  assert.match(rendered, /\/tree\/a{40}\/system\/skills\/Mixed%20Case%20%2B%20caf%C3%A9\?plain=1#readme/);
  assert.equal(rendered.match(/\/tree\//g)?.length, 2);
  assert.deepEqual(calls, [
    ["system/skills/Mixed Case + café", "directory"],
    ["system/skills/Mixed Case + café", "directory"],
  ]);
  for (const link of ["../system/skills/Mixed", "../system/linked-skill/", "../vendor/submodule/"]) {
    assert.throws(() => rewriteRepositoryMarkdown(`[broken](${link})`, options), /does not exist/);
  }
  assert.throws(() => rewriteRepositoryMarkdown("[file with slash](../system/skills/Mixed%20Case%20%2B%20caf%C3%A9/SKILL.md/)", options));
  assert.throws(() => rewriteRepositoryMarkdown("![directory](../system/skills/Mixed%20Case%20%2B%20caf%C3%A9/)", options), /unsupported local media type/);
  for (const link of ["../../../escape/", "../system/%ZZ/"]) {
    assert.throws(() => rewriteRepositoryMarkdown(`[broken](${link})`, options), /stay beneath|malformed percent-encoding/);
  }
});

test("an image-suffixed committed directory is not accepted as media", async () => {
  const root = await portalFixture();
  try {
    await mkdir(path.join(root, "docs/images.png"), { recursive: true });
    await writeFile(path.join(root, "docs/images.png/member.txt"), "directory member\n");
    await writeFile(path.join(root, "docs/guide.md"), "# Guide\n\n![Not an image](images.png)\n");
    commitFixture(root, "add image-suffixed directory");
    assert.match(runAdapter(root, false).stderr, /referenced media must be one committed regular file/);
  } finally { await rm(root, treeRemoval); }
});

test("portal-owned Markdown fragments must match rendered heading anchors", () => {
  const sourceAnchors = new Map([
    ["docs/guide.md", headingAnchors("# Guide\n\n## Local outcome\n")],
    ["docs/decision.md", headingAnchors("# Decision\n\n## Café result\n\n## Repeat\n\n## Repeat\n")],
  ]);
  const options = {
    sourcePath: "docs/guide.md",
    sourceRoutes: new Map([["docs/decision.md", "system/decision"]]),
    base: "/",
    strictTargets: new Map(),
    mediaReferences: new Map(),
    sourceAnchors,
  };
  assert.match(rewriteRepositoryMarkdown("[Local](#local-outcome)", options), /#local-outcome/);
  assert.match(rewriteRepositoryMarkdown("[Encoded](decision.md#caf%C3%A9-result)", options), /caf%C3%A9-result/);
  assert.match(rewriteRepositoryMarkdown("[Second](decision.md#repeat-1)", options), /#repeat-1/);
  for (const link of ["#missing", "decision.md#repeat-2", "decision.md#caf%25C3%25A9-result", "decision.md#bad%ZZ"]) {
    assert.throws(() => rewriteRepositoryMarkdown(`[Broken](${link})`, options), /fragment/);
  }
});

test("strict IDs preview outside code but code examples remain literal", () => {
  const targets = new Map([["ADR-0048", { route: "/system/decisions/adr-0048/", title: "Decision", status: "accepted", source_path: "docs/decisions/ADR-0048.md" }]]);
  const rendered = rewriteRepositoryMarkdown("ADR-0048 and `ADR-0048`", { sourcePath: "docs/guide.md", sourceRoutes: new Map(), base: "/", strictTargets: targets, mediaReferences: new Map() });
  assert.match(rendered, /<a href="\/system\/decisions\/adr-0048\/" aria-describedby="portal-preview-[^"]+">ADR-0048<\/a>/);
  assert.match(rendered, /`ADR-0048`/);
  const examples = "CAP-101\n~~~text\nCAP-102\n~~~\n<!-- CAP-103 -->\n`CAP-104`";
  assert.deepEqual(referencedIds(examples), ["CAP-101"]);
  assert.match(rewriteRepositoryMarkdown(examples, { sourcePath: "docs/guide.md", sourceRoutes: new Map(), base: "/", strictTargets: new Map([["CAP-101", { route: "/cap/", title: "Capability", source_path: "docs/capabilities.md" }]]), mediaReferences: new Map() }), /^<span class="portal-id-preview">/);
  assert.doesNotMatch(rewriteRepositoryMarkdown(examples, { sourcePath: "docs/guide.md", sourceRoutes: new Map(), base: "/", strictTargets: new Map(), mediaReferences: new Map() }), /CAP-103/);
});

test("only the canonical capability registry treats YAML fences as identities", () => {
  const capability = "~~~yaml\nid: CAP-101\nepics: [EPC-101]\nadrs: [ADR-101]\n~~~";
  assert.deepEqual(collectPageIds({}, capability, "docs/capabilities.md"), ["CAP-101"]);
  assert.deepEqual(extractPageRelationships({}, capability, "docs/capabilities.md"), [
    { type: "epic", target: "EPC-101", source_id: "CAP-101" }, { type: "decision", target: "ADR-101", source_id: "CAP-101" },
  ]);
  assert.deepEqual(collectPageIds({}, capability, "docs/example.md"), []);
  assert.throws(() => collectPageIds({}, `${capability}\n${capability}`, "docs/capabilities.md"), /duplicate identity/);
});

test("work-record aliases and base paths produce canonical relationships and links", () => {
  const relationships = extractPageRelationships({ epic_id: "EPC-005", specs: ["SPC-005"], depends_on: ["TSK-008"], adrs: ["ADR-0048"] }, "", "project-management/tasks/TSK-009.md");
  assert.deepEqual(relationships.map(({ type }) => type), ["epic", "spec", "depends_on", "decision"]);
  assert.equal(validateBase("/guide/"), "/guide/");
  assert.equal(validateBase("/guide-v2/_docs~1/"), "/guide-v2/_docs~1/");
  assert.equal(withBase("/guide/", "system/architecture"), "/guide/system/architecture/");
  for (const invalid of [
    "guide/", "/guide", "/../guide/", "/guide/?x=1", "/guide//", "/café/", "/%2e/", "/%252e/",
    "/\"><script>alert(1)</script><a href=\"/", "/\" autofocus onfocus=\"alert(1)\" x=\"/",
  ]) assert.throws(() => validateBase(invalid), invalid);
});

test("portal configuration is closed, bounded, and deeply typed", async () => {
  const valid = { schema_version: 1, title: "Guide", description: "Repository guide", theme: "signal", repository_url: null, repository_root: "..", release_version: null, primitive_tokens: null, source_roots: ["docs"], exclude: [], layers: [
    { id: "orient", label: "Orient", description: "Start", paths: ["docs/product.md"] },
    { id: "system", label: "System", description: "Architecture", prefixes: ["docs/decisions"] },
    { id: "reference", label: "Reference", description: "Other", fallback: true },
  ], base: "/" };
  assert.equal(validatePortalConfig(valid), valid);
  const withTokens = { ...valid, primitive_tokens: "guide/primitive-tokens.json" };
  assert.equal(validatePortalConfig(withTokens), withTokens);
  for (const primitive_tokens of [{ path: "guide/primitive-tokens.json" }, "/tokens.json", "../tokens.json"]) {
    assert.throws(() => validatePortalConfig({ ...valid, primitive_tokens }), /primitive_tokens/);
  }
  assert.throws(() => validatePortalConfig({ ...valid, allow_html: true }), /unknown key/);
  assert.throws(() => validatePortalConfig({ ...valid, source_roots: "docs" }), /source_roots/);
  assert.throws(() => validatePortalConfig({ ...valid, repository_url: "https://user:secret@example.com/repo" }), /credentials/);
  assert.throws(() => validatePortalConfig({ ...valid, layers: valid.layers.map((layer) => ({ ...layer, fallback: true })) }), /exactly one/);
  // A case-insensitive file system makes two sources that differ only by case
  // the same page, so the shared contract the Rust verifier also reads keeps
  // both refusals identical.
  const carriers = JSON.parse(await readFile(new URL("./fixtures/carrier-contract.json", import.meta.url), "utf8"));
  for (const page_carriers of carriers.page_carriers.accepted) {
    assert.doesNotThrow(() => validatePortalConfig({ ...valid, page_carriers }), JSON.stringify(page_carriers));
  }
  for (const { name, carriers: page_carriers } of carriers.page_carriers.rejected) {
    assert.throws(() => validatePortalConfig({ ...valid, page_carriers }), /duplicate page_carriers entry/, name);
  }
});

test("primitive-token influence is narrow, closed, and contrast checked", () => {
  assert.deepEqual(validatePrimitiveTokens({ schema_version: 1, light: { accent: "#005f56" }, dark: { accent: "#72e2cf" } }, "signal"), { schema_version: 1, light: { accent: "#005f56" }, dark: { accent: "#72e2cf" } });
  assert.throws(() => validatePrimitiveTokens({ schema_version: 1, light: { accent: "#ffffff" }, dark: { accent: "#72e2cf" } }, "signal"), /contrast/);
  assert.throws(() => validatePrimitiveTokens({ schema_version: 1, light: { accent: "#005f56", font: "Product" }, dark: { accent: "#72e2cf" } }, "signal"), /exactly one/);
  assert.throws(() => validatePrimitiveTokens({ schema_version: 1, colors: { light: { accent: "#005f56" }, dark: { accent: "#72e2cf" } } }, "signal"), /exactly schema_version, light, and dark/);
  assert.doesNotThrow(() => validatePrimitiveTokens({ schema_version: 1, light: { accent: "#005f56" }, dark: { accent: "#72e2cf" } }, "folio"));
  // These passed the old approximate theme surfaces, but not the actual
  // reader-selectable surface/selected-background combinations. The values
  // hold the approved near-white surfaces in every selectable skin.
  for (const [mode, accent] of [["light", "#737373"], ["dark", "#858585"], ["light", "#7a7a7a"]]) {
    const tokens = { schema_version: 1, light: { accent: "#005f56" }, dark: { accent: "#72e2cf" }, [mode]: { accent } };
    assert.throws(() => validatePrimitiveTokens(tokens, "signal"), /contrast/);
  }
});

test("documented public logo uses source-relative supported media", () => {
  const mediaReferences = new Map();
  const options = { sourcePath: "docs/product.md", sourceRoutes: new Map(), base: "/guide/", strictTargets: new Map(), mediaReferences };
  const rendered = rewriteRepositoryMarkdown("![Repository logo](../guide/public/brand/logo.png)", options);
  assert.match(rendered, /!\[Repository logo\]\(\/guide\/media\/[a-f0-9]{16}-logo\.png\)/);
  assert.equal(mediaReferences.size, 1);
  assert.ok(mediaReferences.has("guide/public/brand/logo.png"));
  assert.throws(() => rewriteRepositoryMarkdown("![Repository logo](/brand/logo.png)", options), /unsupported Markdown URL/);
  assert.throws(() => rewriteRepositoryMarkdown("![Repository logo](../guide/public/brand/logo.svg)", options), /unsupported local media type/);
});

test("source excerpts skip metadata, comments, headings, and example fences", () => {
  const excerpt = excerptFor("---\nid: TSK-101\n---\n# Title\n<!-- note -->\n~~~text\nnot evidence\n~~~\n\nFirst grounded line.\nSecond line.\n");
  assert.deepEqual(excerpt, { start: 10, end: 11, text: "First grounded line.\nSecond line." });
});

test("corpus publication preserves unknown files and rolls every directory back on failure", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-test-"));
  try {
    const corpus = (version) => [
      { live: ".portal/generated", files: new Map([["evidence.json", `evidence-${version}`]]) },
      { live: "src/content/docs", files: new Map([["index.md", `content-${version}`]]) },
      { live: "public", preserveUnknown: true, files: new Map([["llms.txt", `public-${version}`]]) },
    ];
    await mkdir(path.join(root, "public"), { recursive: true });
    await writeFile(path.join(root, "public/favicon.svg"), "user-owned");
    await publishOwnedCorpus(root, corpus("one"));
    await writeFile(path.join(root, "public/notes.txt"), "keep me");
    await assert.rejects(publishOwnedCorpus(root, corpus("two"), { faultAt: "after-publish-1" }), /injected publication failure/);
    assert.equal(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"), "evidence-one");
    assert.equal(await readFile(path.join(root, "src/content/docs/index.md"), "utf8"), "content-one");
    assert.equal(await readFile(path.join(root, "public/llms.txt"), "utf8"), "public-one");
    assert.equal(await readFile(path.join(root, "public/notes.txt"), "utf8"), "keep me");
    await mkdir(path.join(root, "public/markdown"), { recursive: true });
    await mkdir(path.join(root, "public/media"), { recursive: true });
    await writeFile(path.join(root, "public/markdown/deleted.md"), "must be pruned");
    await writeFile(path.join(root, "public/media/deleted.png"), "must be pruned");
    await publishOwnedCorpus(root, corpus("two"));
    assert.equal(await readFile(path.join(root, "public/notes.txt"), "utf8"), "keep me");
    await assert.rejects(readFile(path.join(root, "public/markdown/deleted.md")), /ENOENT/);
    await assert.rejects(readFile(path.join(root, "public/media/deleted.png")), /ENOENT/);
  } finally { await rm(root, treeRemoval); }
});

test("corpus publication keeps a preserved public file's mode", { skip: process.platform === "win32" }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-mode-"));
  try {
    await mkdir(path.join(root, "public"), { recursive: true });
    await writeFile(path.join(root, "public/notes.txt"), "kept");
    await chmod(path.join(root, "public/notes.txt"), 0o640);
    await publishOwnedCorpus(root, [{ live: "public", preserveUnknown: true, files: new Map([["llms.txt", "generated"]]) }]);
    assert.equal(await readFile(path.join(root, "public/notes.txt"), "utf8"), "kept");
    assert.equal((await lstat(path.join(root, "public/notes.txt"))).mode & 0o777, 0o640);
    assert.equal((await lstat(path.join(root, "public/llms.txt"))).mode & 0o777, 0o600);
  } finally { await rm(root, treeRemoval); }
});

test("adaptation leaves committed public files at their git mode", { skip: process.platform === "win32", timeout: 120_000 }, async () => {
  const root = await selfContainedPortalFixture();
  try {
    const committed = git(root, ["ls-files", "-s", "public"]).trim().split("\n").filter(Boolean)
      .map((line) => ({ mode: line.split(" ")[0], file: line.split("\t")[1] }));
    assert.ok(committed.length > 0, "the fixture commits public files");
    for (const { file } of committed) await chmod(path.join(root, file), 0o644);
    runLocalAdapter(root);
    for (const { mode, file } of committed) {
      assert.equal((await lstat(path.join(root, file))).mode & 0o777, mode === "100755" ? 0o755 : 0o644, file);
    }
  } finally { await rm(root, treeRemoval); }
});

test("authoritative public publication refuses unknown active files", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-authority-"));
  try {
    await mkdir(path.join(root, "public"));
    await writeFile(path.join(root, "public/rogue.html"), "<script>rogue()</script>");
    await assert.rejects(publishOwnedCorpus(root, [
      { live: "public", preserveUnknown: false, files: new Map([["favicon.svg", "committed"]]) },
    ]), /refusing uncommitted portal file/);
    assert.equal(await readFile(path.join(root, "public/rogue.html"), "utf8"), "<script>rogue()</script>");
  } finally { await rm(root, treeRemoval); }
});

test("publication recovery is coherent at every crash boundary", async () => {
  const boundaries = ["after-journal", "after-prepare-0", "after-prepare-1", "after-prepare-2", "after-prepared", "after-backup-0", "after-publish-0", "after-backup-1", "after-publish-1", "after-backup-2", "after-publish-2", "after-commit"];
  for (const boundary of boundaries) {
    const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-crash-"));
    const corpus = (version) => [
      { live: ".portal/generated", files: new Map([["evidence.json", `evidence-${version}`]]) },
      { live: "src/content/docs", files: new Map([["index.md", `content-${version}`]]) },
      { live: "public", preserveUnknown: true, files: new Map([["llms.txt", `public-${version}`]]) },
    ];
    try {
      await mkdir(path.join(root, "public"), { recursive: true });
      await writeFile(path.join(root, "public/favicon.svg"), "user-owned");
      await publishOwnedCorpus(root, corpus("one"));
      await assert.rejects(publishOwnedCorpus(root, corpus("two"), { faultAt: boundary, simulateCrash: true }), /injected publication failure/);
      await recoverOwnedCorpus(root);
      const expected = boundary === "after-commit" ? "two" : "one";
      assert.equal(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"), `evidence-${expected}`);
      assert.equal(await readFile(path.join(root, "src/content/docs/index.md"), "utf8"), `content-${expected}`);
      assert.equal(await readFile(path.join(root, "public/llms.txt"), "utf8"), `public-${expected}`);
      assert.equal(await readFile(path.join(root, "public/favicon.svg"), "utf8"), "user-owned");
    } finally { await rm(root, treeRemoval); }
  }
});

test("forged publication journals fail closed without touching outside files", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-journal-"));
  try {
    await mkdir(path.join(root, ".portal"), { recursive: true });
    const sentinel = path.join(root, "sentinel.txt");
    await writeFile(sentinel, "safe");
    const forged = { schema_version: 1, phase: "prepared", stage_root: "../..", backup_root: ".portal/.publish-backup-x", groups: [
      { live: "public", stage: "../../0", backup: ".portal/.publish-backup-x/0", had_live: true },
    ] };
    await writeFile(path.join(root, ".portal/publish-transaction.json"), JSON.stringify(forged));
    await assert.rejects(recoverOwnedCorpus(root), /path|journal|stage_root/);
    assert.equal(await readFile(sentinel, "utf8"), "safe");
  } finally { await rm(root, treeRemoval); }
});

test("an active publication lease blocks contenders without changing live output", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-lease-"));
  try {
    const now = Date.now();
    await mkdir(path.join(root, ".portal/publish.lock"), { recursive: true });
    await writeFile(path.join(root, ".portal/publish.lock/owner.json"), JSON.stringify({
      schema_version: 1, token: "a".repeat(48), created_at_ms: now, heartbeat_at_ms: now,
    }));
    await mkdir(path.join(root, "public"), { recursive: true });
    await writeFile(path.join(root, "public/sentinel.txt"), "untouched");
    await assert.rejects(publishOwnedCorpus(root, [
      { live: "public", preserveUnknown: true, files: new Map([["llms.txt", "new"]]) },
    ]), /already in progress/);
    assert.equal(await readFile(path.join(root, "public/sentinel.txt"), "utf8"), "untouched");
    await assert.rejects(readFile(path.join(root, ".portal/publish-transaction.json")), /ENOENT/);
  } finally { await rm(root, treeRemoval); }
});

test("one workflow lease covers a complete build or check sequence", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-"));
  try {
    let contender = null;
    await withWorkflowLease(root, async () => {
      contender = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
      await writeFile(path.join(root, "sequence.txt"), "adapter\nastro\nevidence\n");
    });
    assert.match(String(contender), /workflow already in progress/);
    assert.equal(await readFile(path.join(root, "sequence.txt"), "utf8"), "adapter\nastro\nevidence\n");
    assert.equal(await withWorkflowLease(root, async () => "next"), "next");
  } finally { await rm(root, treeRemoval); }
});

test("an ownerless workflow directory is preserved rather than reclaimed without identity", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-incomplete-workflow-"));
  try {
    const lock = path.join(root, ".portal/workflow.lock");
    await mkdir(lock, { recursive: true });
    const stale = new Date(Date.now() - 10_000);
    await utimes(lock, stale, stale);
    await assert.rejects(withWorkflowLease(root, async () => "unsafe"), /stable regular|directory/);
    assert.equal((await lstat(lock)).isDirectory(), true);
  } finally { await rm(root, treeRemoval); }
});

test("a stalled workflow candidate cannot delete the atomic winner", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-candidate-race-"));
  try {
    let candidateReady;
    const ready = new Promise((resolve) => { candidateReady = resolve; });
    let resumeCreator;
    const resume = new Promise((resolve) => { resumeCreator = resolve; });
    let releaseWinner;
    const winnerHeld = new Promise((resolve) => { releaseWinner = resolve; });
    const creator = withWorkflowLease(root, async () => "creator", {
      afterCandidateReady: async (candidate, lease) => {
        const stale = Date.now() - 10_000;
        await writeFile(path.join(candidate, "owner.json"), JSON.stringify({ ...lease, created_at_ms: stale, heartbeat_at_ms: stale }));
        candidateReady();
        await resume;
      },
    }).catch((error) => error);
    await ready;
    let winnerToken;
    const winner = withWorkflowLease(root, async () => {
      winnerToken = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token;
      await winnerHeld;
      return "winner";
    });
    await waitUntil(() => winnerToken !== undefined);
    resumeCreator();
    const creatorResult = await creator;
    assert.match(String(creatorResult), /already in progress/);
    assert.equal(JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token, winnerToken);
    releaseWinner();
    assert.equal(await winner, "winner");
  } finally { await rm(root, treeRemoval); }
});

test("recovery revalidates a candidate published after its active-claim snapshot", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-recovery-snapshot-race-"));
  try {
    let candidateReady;
    const candidateIsReady = new Promise((resolve) => { candidateReady = resolve; });
    let publishCandidate;
    const publish = new Promise((resolve) => { publishCandidate = resolve; });
    let snapshotReady;
    const snapshotIsReady = new Promise((resolve) => { snapshotReady = resolve; });
    let resumeRecovery;
    const recover = new Promise((resolve) => { resumeRecovery = resolve; });
    let releaseWinner;
    const winnerHeld = new Promise((resolve) => { releaseWinner = resolve; });
    let winnerToken;
    const winner = withWorkflowLease(root, async () => {
      winnerToken = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token;
      await winnerHeld;
      return "winner";
    }, {
      afterCandidateReady: async (candidate, lease) => {
        const stale = Date.now() - 10_000;
        await writeFile(path.join(candidate, "owner.json"), JSON.stringify({ ...lease, created_at_ms: stale, heartbeat_at_ms: stale }));
        candidateReady();
        await publish;
      },
    });
    await candidateIsReady;
    const reclaimer = withWorkflowLease(root, async () => "unexpected", {
      afterRecoverySnapshot: async ({ activeToken }) => {
        assert.equal(activeToken, null);
        snapshotReady();
        await recover;
      },
    }).catch((error) => error);
    await snapshotIsReady;
    publishCandidate();
    await waitUntil(() => winnerToken !== undefined);
    resumeRecovery();
    assert.match(String(await reclaimer), /already in progress/);
    const candidate = path.join(root, `.portal/.workflow-lock-candidate-${winnerToken}`);
    assert.equal(JSON.parse(await readFile(path.join(candidate, "owner.json"), "utf8")).token, winnerToken);
    assert.equal(JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token, winnerToken);
    releaseWinner();
    assert.equal(await winner, "winner");
    assert.equal(await withWorkflowLease(root, async () => "future"), "future");
  } finally { await rm(root, treeRemoval); }
});

test("failed creator verification repairs only its identity-bound claim and candidate", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-failed-creator-"));
  try {
    const unrelatedToken = "b".repeat(48);
    const unrelated = path.join(root, `.portal/.workflow-lock-candidate-${unrelatedToken}`);
    const result = await withWorkflowLease(root, async () => "unexpected", {
      afterClaimPublished: async (candidate, lease) => {
        const unrelatedLease = { schema_version: 1, token: unrelatedToken, created_at_ms: Date.now(), heartbeat_at_ms: Date.now() };
        await mkdir(unrelated);
        await writeFile(path.join(unrelated, "owner.json"), JSON.stringify(unrelatedLease));
        await rename(candidate, path.join(root, `.portal/.workflow-lock-recovery-${lease.token}`));
      },
    }).catch((error) => error);
    assert.match(String(result), /could not acquire/);
    await assert.rejects(readFile(path.join(root, ".portal/workflow.lock")), /ENOENT/);
    assert.equal(JSON.parse(await readFile(path.join(unrelated, "owner.json"), "utf8")).token, unrelatedToken);
    assert.equal(await withWorkflowLease(root, async () => "future"), "future");
    assert.equal(JSON.parse(await readFile(path.join(unrelated, "owner.json"), "utf8")).token, unrelatedToken);
  } finally { await rm(root, treeRemoval); }
});

test("a stalled stale-lease reclaimer cannot remove a later winner", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-reclaimer-race-"));
  try {
    const stale = Date.now() - 5 * 60 * 60 * 1000;
    const staleLease = {
      schema_version: 1, token: "a".repeat(48), created_at_ms: stale, heartbeat_at_ms: stale,
    };
    const staleCandidate = path.join(root, `.portal/.workflow-lock-candidate-${staleLease.token}`);
    await mkdir(staleCandidate, { recursive: true });
    await writeFile(path.join(staleCandidate, "owner.json"), JSON.stringify(staleLease));
    await writeFile(path.join(root, ".portal/workflow.lock"), JSON.stringify(staleLease));
    let reclaimReady;
    const ready = new Promise((resolve) => { reclaimReady = resolve; });
    let resumeReclaimer;
    const resume = new Promise((resolve) => { resumeReclaimer = resolve; });
    let releaseWinner;
    const winnerHeld = new Promise((resolve) => { releaseWinner = resolve; });
    const reclaimer = withWorkflowLease(root, async () => "reclaimer", {
      afterStaleRename: async () => { reclaimReady(); await resume; },
    }).catch((error) => error);
    await ready;
    let winnerToken;
    const winner = withWorkflowLease(root, async () => {
      winnerToken = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token;
      await winnerHeld;
      return "winner";
    });
    await waitUntil(() => winnerToken !== undefined);
    resumeReclaimer();
    assert.match(String(await reclaimer), /already in progress/);
    assert.equal(JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token, winnerToken);
    releaseWinner();
    assert.equal(await winner, "winner");
  } finally { await rm(root, treeRemoval); }
});

test("claim retirement preserves a replacement published after the expected claim leaves", async () => {
  for (const reason of ["reclaim", "release", "failed"]) {
    const root = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-workflow-retire-${reason}-`));
    try {
      let retirementReady;
      const retirementIsReady = new Promise((resolve) => { retirementReady = resolve; });
      let resumeRetirement;
      const resume = new Promise((resolve) => { resumeRetirement = resolve; });
      const hooks = {
        beforeClaimRetirement: async ({ reason: actual }) => {
          assert.equal(actual, reason);
          retirementReady();
          await resume;
        },
      };
      let operation;
      if (reason === "reclaim") {
        const stale = Date.now() - 5 * 60 * 60 * 1000;
        const lease = { schema_version: 1, token: "a".repeat(48), created_at_ms: stale, heartbeat_at_ms: stale };
        const candidate = path.join(root, `.portal/.workflow-lock-candidate-${lease.token}`);
        await mkdir(candidate, { recursive: true });
        await writeFile(path.join(candidate, "owner.json"), JSON.stringify(lease));
        await writeFile(path.join(root, ".portal/workflow.lock"), JSON.stringify(lease));
        operation = withWorkflowLease(root, async () => "unexpected", hooks).catch((error) => error);
      } else if (reason === "release") {
        operation = withWorkflowLease(root, async () => "released", hooks);
      } else {
        hooks.afterClaimPublished = async (candidate, lease) => {
          await rename(candidate, path.join(root, `.portal/.workflow-lock-recovery-${lease.token}`));
        };
        operation = withWorkflowLease(root, async () => "unexpected", hooks).catch((error) => error);
      }
      await retirementIsReady;
      await rm(path.join(root, ".portal/workflow.lock"));
      let replacementToken;
      let replacementReady;
      const replacementIsReady = new Promise((resolve) => { replacementReady = resolve; });
      let releaseReplacement;
      const replacementHeld = new Promise((resolve) => { releaseReplacement = resolve; });
      const replacement = withWorkflowLease(root, async () => {
        replacementToken = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token;
        replacementReady();
        await replacementHeld;
        return "replacement";
      });
      await replacementIsReady;
      resumeRetirement();
      const result = await operation;
      if (reason === "release") assert.equal(result, "released");
      else assert.match(String(result), reason === "reclaim" ? /already in progress/ : /could not acquire/);
      assert.equal(JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token, replacementToken);
      releaseReplacement();
      assert.equal(await replacement, "replacement");
      assert.equal(await withWorkflowLease(root, async () => "future"), "future");
    } finally { await rm(root, treeRemoval); }
  }
});

test("a replacement released while displaced cannot be resurrected", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-displaced-release-"));
  try {
    const stale = Date.now() - 5 * 60 * 60 * 1000;
    const staleLease = { schema_version: 1, token: "a".repeat(48), created_at_ms: stale, heartbeat_at_ms: stale };
    const staleCandidate = path.join(root, `.portal/.workflow-lock-candidate-${staleLease.token}`);
    await mkdir(staleCandidate, { recursive: true });
    await writeFile(path.join(staleCandidate, "owner.json"), JSON.stringify(staleLease));
    await writeFile(path.join(root, ".portal/workflow.lock"), JSON.stringify(staleLease));
    let retirementReady;
    const retirementIsReady = new Promise((resolve) => { retirementReady = resolve; });
    let moveClaim;
    const move = new Promise((resolve) => { moveClaim = resolve; });
    let claimMoved;
    const claimIsMoved = new Promise((resolve) => { claimMoved = resolve; });
    let inspectMovedClaim;
    const inspect = new Promise((resolve) => { inspectMovedClaim = resolve; });
    const reclaimer = withWorkflowLease(root, async () => "reclaimer", {
      beforeClaimRetirement: async ({ reason }) => {
        if (reason !== "reclaim") return;
        retirementReady();
        await move;
      },
      afterClaimMoved: async ({ reason }) => {
        if (reason !== "reclaim") return;
        claimMoved();
        await inspect;
      },
    });
    await retirementIsReady;
    await rm(path.join(root, ".portal/workflow.lock"));
    let replacementToken;
    let replacementReady;
    const replacementIsReady = new Promise((resolve) => { replacementReady = resolve; });
    let releaseReplacement;
    const replacementHeld = new Promise((resolve) => { releaseReplacement = resolve; });
    const replacement = withWorkflowLease(root, async () => {
      replacementToken = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token;
      replacementReady();
      await replacementHeld;
      return "replacement";
    });
    await replacementIsReady;
    moveClaim();
    await claimIsMoved;
    releaseReplacement();
    assert.equal(await replacement, "replacement");
    await assert.rejects(readFile(path.join(root, `.portal/.workflow-lock-candidate-${replacementToken}/owner.json`)), /ENOENT/);
    inspectMovedClaim();
    assert.equal(await reclaimer, "reclaimer");
    const debris = (await readdir(path.join(root, ".portal"))).filter((name) => name.includes(replacementToken));
    assert.deepEqual(debris, []);
    await assert.rejects(readFile(path.join(root, ".portal/workflow.lock")), /ENOENT/);
    assert.equal(await withWorkflowLease(root, async () => "future"), "future");
  } finally { await rm(root, treeRemoval); }
});

test("recovery honors displaced-claim liveness at both restoration crash boundaries", async () => {
  for (const boundary of ["before-restore", "after-relink"]) {
    const root = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-workflow-displaced-crash-${boundary}-`));
    try {
      const portal = path.join(root, ".portal");
      const token = "b".repeat(48);
      const lease = { schema_version: 1, token, created_at_ms: Date.now(), heartbeat_at_ms: Date.now() };
      const candidate = path.join(portal, `.workflow-lock-candidate-${token}`);
      const retired = path.join(portal, `.workflow-lock-reclaim-${"a".repeat(48)}-${"c".repeat(24)}.json`);
      await mkdir(candidate, { recursive: true });
      const owner = path.join(candidate, "owner.json");
      await writeFile(owner, JSON.stringify(lease));
      await link(owner, retired);
      if (boundary === "after-relink") {
        await link(owner, path.join(portal, "workflow.lock"));
        await rm(candidate, { recursive: true });
      } else {
        const blocked = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
        assert.match(String(blocked), /already in progress/);
        assert.equal(JSON.parse(await readFile(path.join(portal, "workflow.lock"), "utf8")).token, token);
        await rm(candidate, { recursive: true });
      }
      assert.equal(await withWorkflowLease(root, async () => "future"), "future");
      assert.deepEqual((await readdir(portal)).filter((name) => name.includes(token)), []);
    } finally { await rm(root, treeRemoval); }
  }
});

test("unverified retired claims are quarantined without regaining authority", { skip: process.platform === "win32" }, async () => {
  for (const mutation of ["corrupt", "swap", "symlink"]) {
    const root = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-workflow-retired-${mutation}-`));
    try {
      const result = await withWorkflowLease(root, async () => "released", {
        afterClaimMoved: async ({ retired, expected }) => {
          if (mutation === "corrupt") await writeFile(retired, "{not-json");
          if (mutation === "swap") {
            // The product identifies a claim by device and inode. Deleting the file first lets a
            // filesystem that reuses freed inodes (ext4, tmpfs) give the replacement the same inode,
            // which is indistinguishable from the original. Build the replacement while the original
            // still exists, so the two inodes cannot be equal on a filesystem that numbers coexisting
            // files uniquely, then move it into place.
            const original = await lstat(retired, { bigint: true });
            const replacement = path.join(root, "swap-replacement.json");
            await writeFile(replacement, JSON.stringify(expected));
            assert.notEqual((await lstat(replacement, { bigint: true })).ino, original.ino);
            await rename(replacement, retired);
          }
          if (mutation === "symlink") {
            const outside = path.join(root, "outside-claim.json");
            await writeFile(outside, JSON.stringify(expected));
            await rm(retired);
            await symlink(outside, retired);
          }
        },
      }).catch((error) => error);
      assert.equal(result?.code, "CODEFLOW_WORKFLOW_CLAIM_QUARANTINED");
      assert.match(String(result), /failed identity verification and was not restored; quarantined/);
      await assert.rejects(readFile(path.join(root, ".portal/workflow.lock")), /ENOENT/);
      const entries = await readdir(path.join(root, ".portal"));
      assert.equal(entries.filter((name) => name.startsWith(".workflow-lock-suspect-")).length, 1);
      assert.equal(entries.some((name) => /^\.workflow-lock-(?:failed|reclaim|release)-/.test(name)), false);
      assert.equal(await withWorkflowLease(root, async () => "future"), "future");
      await assert.rejects(readFile(path.join(root, ".portal/workflow.lock")), /ENOENT/);
    } finally { await rm(root, treeRemoval); }
  }
});

test("recovery quarantines invalid retired debris once and bounds diagnostics", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-suspect-recovery-"));
  try {
    const portal = path.join(root, ".portal");
    await mkdir(portal);
    const token = "a".repeat(48);
    await writeFile(path.join(portal, `.workflow-lock-release-${token}-${"b".repeat(24)}.json`), "{invalid");
    const first = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.equal(first?.code, "CODEFLOW_WORKFLOW_CLAIM_QUARANTINED");
    assert.equal(await withWorkflowLease(root, async () => "recovered"), "recovered");
    for (let index = 1; index < 64; index += 1) {
      await writeFile(path.join(portal, `.workflow-lock-suspect-${token}-${index.toString(16).padStart(24, "0")}`), "diagnostic");
    }
    assert.equal(await withWorkflowLease(root, async () => "at-budget"), "at-budget");
    await writeFile(path.join(portal, `.workflow-lock-suspect-${token}-${"f".repeat(24)}`), "over-budget");
    await assert.rejects(withWorkflowLease(root, async () => "unexpected"), /too many candidates/);
  } finally { await rm(root, treeRemoval); }
});

// A workflow lease written by hand: its candidate directory and the claim
// linked to it, as the real acquisition publishes them.
async function plantWorkflowLease(root, fields) {
  const token = randomBytes(24).toString("hex");
  const now = Date.now();
  const lease = { schema_version: 1, token, created_at_ms: now - 2 * 3_600_000, heartbeat_at_ms: now - 3_600_000, ...fields };
  const candidate = path.join(root, `.portal/.workflow-lock-candidate-${token}`);
  await mkdir(candidate, { recursive: true });
  await writeFile(path.join(candidate, "owner.json"), JSON.stringify(lease));
  await link(path.join(candidate, "owner.json"), path.join(root, ".portal/workflow.lock"));
  return lease;
}

async function exitedProcessId() {
  const child = spawn(process.execPath, ["-e", ""], { stdio: "ignore" });
  await new Promise((resolve) => child.once("exit", resolve));
  return child.pid;
}

async function captureStderr(action) {
  const original = process.stderr.write;
  const lines = [];
  process.stderr.write = (chunk) => { lines.push(String(chunk)); return true; };
  try { return { result: await action(), lines }; }
  finally { process.stderr.write = original; }
}

// A coordinator in its own process: it takes the lease, optionally starts a
// writer it records, then waits to be killed.
async function startLeaseCoordinator(root, { writer = false } = {}) {
  const script = path.join(root, "lease-coordinator.mjs");
  await writeFile(script, `
    import { spawn } from "node:child_process";
    import { writeFileSync } from "node:fs";
    import { withWorkflowLease } from ${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)};
    await withWorkflowLease(process.argv[2], async (writers) => {
      let writer = null;
      if (process.argv[3] === "writer") {
        writer = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
        await writers.recordWriter(writer.pid);
      }
      writeFileSync(process.argv[2] + "/.coordinator-ready", JSON.stringify({ pid: process.pid, writer: writer?.pid ?? null }));
      setInterval(() => {}, 1000);
      await new Promise(() => {});
    });
  `);
  const coordinator = spawn(process.execPath, [script, root, writer ? "writer" : "none"], { stdio: "ignore" });
  await waitUntil(async () => readFile(path.join(root, ".coordinator-ready")).then(() => true, () => false));
  const ready = JSON.parse(await readFile(path.join(root, ".coordinator-ready"), "utf8"));
  const exited = new Promise((resolve) => coordinator.once("exit", resolve));
  return { ready, exited, kill: async () => { coordinator.kill("SIGKILL"); await exited; } };
}

const processAlive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };

test("a workflow lease records its owner and a lease without one is still read", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-owner-"));
  try {
    await withWorkflowLease(root, async (writers) => {
      const claim = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8"));
      assert.deepEqual(claim.owner, { pid: process.pid, host: os.hostname(), writers: [], starting: 0, groups: process.platform !== "win32" });
      await writers.recordWriter(4_000_001);
      const candidate = path.join(root, `.portal/.workflow-lock-candidate-${claim.token}/owner.json`);
      assert.deepEqual(JSON.parse(await readFile(candidate, "utf8")).owner.writers, [4_000_001]);
      await writers.forgetWriter(4_000_001);
      assert.deepEqual(JSON.parse(await readFile(candidate, "utf8")).owner.writers, []);
    });
    await plantWorkflowLease(root, {});
    const blocked = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(blocked), /workflow already in progress/);
  } finally { await rm(root, treeRemoval); }
});

test("a lease whose coordinator was killed with SIGKILL is reclaimed at once", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-dead-"));
  try {
    const coordinator = await startLeaseCoordinator(root);
    const live = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(live), new RegExp(`workflow already in progress \\(live process ids: ${coordinator.ready.pid}\\)`));
    await coordinator.kill();
    const { result, lines } = await captureStderr(() => withWorkflowLease(root, async () => "reclaimed"));
    assert.equal(result, "reclaimed");
    assert.equal(lines.length, 1);
    assert.match(lines[0], new RegExp(`owner \\(process ${coordinator.ready.pid} on ${os.hostname()}\\) has exited.* \\d+s old lease\\n$`));
  } finally { await rm(root, treeRemoval); }
});

test("a live writer blocks a lease whose coordinator was killed until it exits", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-writer-"));
  let writerPid = null;
  try {
    const coordinator = await startLeaseCoordinator(root, { writer: true });
    writerPid = coordinator.ready.writer;
    await coordinator.kill();
    assert.equal(processAlive(writerPid), true);
    const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), new RegExp(`workflow already in progress \\(live process ids: ${writerPid}\\)`));
    process.kill(writerPid, "SIGKILL");
    await waitUntil(() => !processAlive(writerPid));
    writerPid = null;
    assert.equal(await withWorkflowLease(root, async () => "reclaimed"), "reclaimed");
  } finally {
    if (writerPid !== null) { try { process.kill(writerPid, "SIGKILL"); } catch { /* already gone */ } }
    await rm(root, treeRemoval);
  }
});

test("a lease whose liveness cannot be decided keeps the age rule", async () => {
  const dead = await exitedProcessId();
  const cases = {
    "another host": { owner: { pid: dead, host: `${os.hostname()}-elsewhere`, writers: [] } },
    "no owner fields": {},
  };
  for (const [name, fields] of Object.entries(cases)) {
    const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-undecided-"));
    try {
      await plantWorkflowLease(root, fields);
      const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
      assert.match(String(refused), /workflow already in progress$/, name);
      await rm(root, treeRemoval);
      await mkdir(root, { recursive: true });
      await plantWorkflowLease(root, { ...fields, created_at_ms: Date.now() - 6 * 3_600_000, heartbeat_at_ms: Date.now() - 5 * 3_600_000 });
      assert.equal(await withWorkflowLease(root, async () => "aged"), "aged", name);
    } finally { await rm(root, treeRemoval); }
  }
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-undecided-"));
  try {
    await plantWorkflowLease(root, { owner: { pid: dead, host: os.hostname(), writers: [] } });
    const refused = await withWorkflowLease(root, async () => "unexpected", { probeProcess: () => "unknown" }).catch((error) => error);
    assert.match(String(refused), /workflow already in progress$/, "permission error");
    await assert.rejects(withWorkflowLease(root, async () => "unexpected", { probeProcess: "no" }), /testHooks are invalid/);
  } finally { await rm(root, treeRemoval); }
});

test("two contenders that find the same dead owner leave one holder", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-dead-race-"));
  try {
    for (let round = 0; round < 5; round += 1) {
      await plantWorkflowLease(root, { owner: { pid: await exitedProcessId(), host: os.hostname(), writers: [] } });
      let holders = 0;
      let most = 0;
      // The holder keeps the lease until the other contender has settled, so a
      // slow machine cannot turn a refusal into a later, legitimate acquisition.
      const contenders = [];
      const contend = (index) => withWorkflowLease(root, async () => {
        holders += 1;
        most = Math.max(most, holders);
        await Promise.race([contenders[1 - index], new Promise((resolve) => setTimeout(resolve, 3000))]);
        holders -= 1;
        return "held";
      }).catch((error) => error);
      const { result } = await captureStderr(async () => {
        contenders.push(contend(0), contend(1));
        return Promise.all(contenders);
      });
      const summary = result.map(String).join(" / ");
      assert.equal(result.filter((outcome) => outcome === "held").length, 1, summary);
      assert.equal(result.filter((outcome) => /workflow already in progress/.test(String(outcome))).length, 1, summary);
      assert.equal(most, 1);
    }
    assert.equal(await withWorkflowLease(root, async () => "future"), "future");
  } finally { await rm(root, treeRemoval); }
});

test("a live owner blocks whatever the age of its lease", async () => {
  const old = { created_at_ms: Date.now() - 6 * 3_600_000, heartbeat_at_ms: Date.now() - 5 * 3_600_000 };
  const dead = await exitedProcessId();
  const cases = {
    "live coordinator": { owner: { pid: process.pid, host: os.hostname(), writers: [], starting: 0 }, live: process.pid },
    "live writer of a dead coordinator": { owner: { pid: dead, host: os.hostname(), writers: [process.pid], starting: 0 }, live: process.pid },
  };
  for (const [name, { owner, live }] of Object.entries(cases)) {
    const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-old-live-"));
    try {
      await plantWorkflowLease(root, { ...old, owner });
      const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
      assert.match(String(refused), new RegExp(`workflow already in progress \\(live process ids: ${live}\\)`), name);
    } finally { await rm(root, treeRemoval); }
  }
});

test("an owner that exited while starting a writer is not reclaimed on its word alone", async () => {
  const dead = await exitedProcessId();
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-starting-"));
  try {
    await plantWorkflowLease(root, { owner: { pid: dead, host: os.hostname(), writers: [], starting: 1 } });
    const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), /workflow already in progress \(its owner exited while starting a writer.*remove \.portal\/workflow\.lock/);
    await rm(root, treeRemoval);
    await mkdir(root, { recursive: true });
    await plantWorkflowLease(root, { created_at_ms: Date.now() - 6 * 3_600_000, heartbeat_at_ms: Date.now() - 5 * 3_600_000, owner: { pid: dead, host: os.hostname(), writers: [], starting: 1 } });
    assert.equal(await withWorkflowLease(root, async () => "expired"), "expired");
  } finally { await rm(root, treeRemoval); }
});

test("a coordinator killed right after it spawned a writer leaves the lease held", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-spawn-gap-"));
  let writer = null;
  try {
    await mkdir(path.join(root, "node_modules/astro/bin"), { recursive: true });
    await writeFile(path.join(root, "node_modules/astro/bin/astro.mjs"), "import { writeFileSync } from 'node:fs'; setInterval(() => writeFileSync('writer-tick', String(Date.now())), 25);");
    const preload = path.join(root, "freeze-spawn.mjs");
    await writeFile(preload, `
      import cp from "node:child_process";
      import { syncBuiltinESMExports } from "node:module";
      import { writeFileSync } from "node:fs";
      const spawn = cp.spawn;
      cp.spawn = function (...args) {
        const child = spawn(...args);
        writeFileSync("spawned-pid", String(child.pid));
        process.kill(process.pid, "SIGSTOP");
        return child;
      };
      syncBuiltinESMExports();
    `);
    const coordinator = spawn(process.execPath, ["--import", preload, path.join(import.meta.dirname, "../scripts/workflow.mjs"), "preview"], { cwd: root, stdio: "ignore" });
    const exited = new Promise((resolve) => coordinator.once("exit", resolve));
    await waitUntil(async () => readFile(path.join(root, "writer-tick")).then(() => true, () => false));
    writer = Number(await readFile(path.join(root, "spawned-pid"), "utf8"));
    coordinator.kill("SIGKILL");
    await exited;
    assert.equal(processAlive(writer), true);
    const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), /workflow already in progress/);
    await assertTicking(path.join(root, "writer-tick"));
  } finally {
    if (writer !== null) { try { process.kill(-writer, "SIGKILL"); } catch { try { process.kill(writer, "SIGKILL"); } catch { /* gone */ } } }
    await rm(root, treeRemoval);
  }
});

test("a writer recorded after the contender read the lease still blocks it", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-snapshot-"));
  let writer = null;
  const coordinatorScript = path.join(root, "snapshot-owner.mjs");
  try {
    await writeFile(coordinatorScript, `
      import { spawn } from "node:child_process";
      import { withWorkflowLease } from ${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)};
      await withWorkflowLease(process.argv[2], async (writers) => {
        process.send("ready");
        await new Promise((resolve) => process.once("message", resolve));
        const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
        await writers.recordWriter(child.pid);
        process.send({ writer: child.pid });
        setInterval(() => {}, 1000);
        await new Promise(() => {});
      });
    `);
    const coordinator = spawn(process.execPath, [coordinatorScript, root], { stdio: ["ignore", "ignore", "ignore", "ipc"] });
    await new Promise((resolve) => coordinator.once("message", resolve));
    let first = true;
    const result = await withWorkflowLease(root, async () => "unexpected", {
      probeProcess: async (pid) => {
        if (first) {
          first = false;
          const recorded = new Promise((resolve) => coordinator.once("message", resolve));
          coordinator.send("record");
          ({ writer } = await recorded);
          const exited = new Promise((resolve) => coordinator.once("exit", resolve));
          coordinator.kill("SIGKILL");
          await exited;
        }
        try { process.kill(pid, 0); return "live"; } catch (error) { return error?.code === "ESRCH" ? "dead" : "unknown"; }
      },
    }).catch((error) => error);
    assert.match(String(result), new RegExp(`workflow already in progress \\(live process ids: ${writer}\\)`));
  } finally {
    if (writer !== null) { try { process.kill(writer, "SIGKILL"); } catch { /* gone */ } }
    await rm(root, treeRemoval);
  }
});

test("the check workflow's test workers keep the lease held after the runner is killed", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-tree-"));
  let worker = null;
  try {
    await mkdir(path.join(root, "scripts"), { recursive: true });
    await mkdir(path.join(root, "tests"));
    for (const file of ["package-lock.json", "scripts/runtime-scripts.json"]) await cp(path.join(import.meta.dirname, "..", file), path.join(root, file));
    for (const file of ["composition", "chrome", "site-server"]) await writeFile(path.join(root, "tests", `${file}.test.mjs`), "");
    await writeFile(path.join(root, "tests/adapter.test.mjs"), "import { writeFileSync } from 'node:fs'; writeFileSync('worker-pid', String(process.pid)); setInterval(() => writeFileSync('worker-tick', String(Date.now())), 25);");
    const coordinator = spawn(process.execPath, [path.join(import.meta.dirname, "../scripts/workflow.mjs"), "check"], { cwd: root, stdio: "ignore" });
    const exited = new Promise((resolve) => coordinator.once("exit", resolve));
    await waitUntil(async () => readFile(path.join(root, "worker-tick")).then(() => true, () => false));
    worker = Number(await readFile(path.join(root, "worker-pid"), "utf8"));
    const claim = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8"));
    const record = JSON.parse(await readFile(path.join(root, `.portal/.workflow-lock-candidate-${claim.token}/owner.json`), "utf8"));
    const [runner] = record.owner.writers;
    coordinator.kill("SIGKILL");
    await exited;
    process.kill(runner, "SIGKILL");
    await waitUntil(() => !processAlive(runner));
    assert.equal(processAlive(worker), true);
    const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), /workflow already in progress \(live process ids: group \d+\)/);
    process.kill(worker, "SIGKILL");
    await waitUntil(() => !processAlive(worker));
    worker = null;
    assert.equal(await withWorkflowLease(root, async () => "reclaimed"), "reclaimed");
  } finally {
    if (worker !== null) { try { process.kill(worker, "SIGKILL"); } catch { /* gone */ } }
    await rm(root, treeRemoval);
  }
});

test("a dead owner stays reclaimable after the clock moved behind its lease", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-clock-"));
  try {
    const script = path.join(root, "clock-owner.mjs");
    await writeFile(script, `
      import { withWorkflowLease } from ${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)};
      const interval = globalThis.setInterval;
      let beat;
      globalThis.setInterval = (callback, ms, ...args) => { if (ms === 30000) beat = callback; return interval(callback, ms, ...args); };
      await withWorkflowLease(process.argv[2], async (writers) => {
        const now = Date.now;
        Date.now = () => now() - 3_600_000;
        beat();
        Date.now = now;
        await writers.forgetWriter(0);
        process.send("clock-written");
        setInterval(() => {}, 1000);
        await new Promise(() => {});
      });
    `);
    const coordinator = spawn(process.execPath, [script, root], { stdio: ["ignore", "ignore", "ignore", "ipc"] });
    await new Promise((resolve) => coordinator.once("message", resolve));
    const exited = new Promise((resolve) => coordinator.once("exit", resolve));
    coordinator.kill("SIGKILL");
    await exited;
    const { result } = await captureStderr(() => withWorkflowLease(root, async () => "reclaimed"));
    assert.equal(result, "reclaimed");
  } finally { await rm(root, treeRemoval); }
});

// A scratch portal root whose astro stand-in is the given source, plus the
// preload that shapes a workflow run: process.kill and persistence faults and a
// spoofed platform, each switched by an environment variable.
async function writerScratch(astroSource) {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-writer-scratch-"));
  await mkdir(path.join(root, "node_modules/astro/bin"), { recursive: true });
  await writeFile(path.join(root, "node_modules/astro/bin/astro.mjs"), astroSource);
  const preload = path.join(root, "fault-preload.mjs");
  await writeFile(preload, `
    import cp from "node:child_process";
    import fsp from "node:fs/promises";
    import { syncBuiltinESMExports } from "node:module";
    import { readFileSync, writeFileSync } from "node:fs";
    if (process.env.FAULT_WIN32) Object.defineProperty(process, "platform", { value: "win32" });
    if (process.env.FAULT_GROUP_KILL) {
      const kill = process.kill;
      process.kill = function (pid, signal) {
        if (pid < 0 && signal === "SIGKILL") throw Object.assign(new Error("EPERM"), { code: "EPERM" });
        return kill.call(process, pid, signal);
      };
    }
    let spawned = null;
    const spawn = cp.spawn;
    cp.spawn = function (...args) { const child = spawn(...args); spawned = child.pid; writeFileSync("spawned-pid", String(child.pid)); return child; };
    if (process.env.FAULT_RECORD) {
      const rename = fsp.rename;
      fsp.rename = async function (from, to) {
        if (String(to).endsWith("owner.json")) {
          let named = false;
          try { named = JSON.parse(readFileSync(from, "utf8")).owner?.writers?.includes(spawned) === true; } catch { /* not a lease record */ }
          if (named) {
            await new Promise((resolve) => setTimeout(resolve, Number(process.env.FAULT_RECORD_DELAY ?? 0)));
            throw Object.assign(new Error("EIO"), { code: "EIO" });
          }
        }
        return rename.call(fsp, from, to);
      };
    }
    syncBuiltinESMExports();
  `);
  return { root, preload };
}

function runWorkflow(scratch, env) {
  const child = spawn(process.execPath, ["--import", scratch.preload, path.join(import.meta.dirname, "../scripts/workflow.mjs"), "preview"], { cwd: scratch.root, stdio: "ignore", env: { ...process.env, ...env } });
  return { child, exited: new Promise((resolve) => child.once("exit", (code) => resolve(code))) };
}

test("an expired unknown snapshot does not hide a writer recorded after it was read", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-unknown-snapshot-"));
  let writer = null;
  try {
    const script = path.join(root, "starting-owner.mjs");
    await writeFile(script, `
      import { spawn } from "node:child_process";
      import { withWorkflowLease } from ${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)};
      const now = Date.now;
      Date.now = () => now() - 5 * 3_600_000;
      await withWorkflowLease(process.argv[2], async (writers) => {
        await writers.beginWriter();
        process.send("ready");
        await new Promise((resolve) => process.once("message", resolve));
        const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
        await writers.recordWriter(child.pid);
        process.send({ writer: child.pid });
        setInterval(() => {}, 1000);
        await new Promise(() => {});
      });
    `);
    const coordinator = spawn(process.execPath, [script, root], { stdio: ["ignore", "ignore", "ignore", "ipc"] });
    await new Promise((resolve) => coordinator.once("message", resolve));
    let first = true;
    const result = await withWorkflowLease(root, async () => "unexpected", {
      probeProcess: async (pid) => {
        if (first) {
          first = false;
          const recorded = new Promise((resolve) => coordinator.once("message", resolve));
          coordinator.send("record");
          ({ writer } = await recorded);
          const exited = new Promise((resolve) => coordinator.once("exit", resolve));
          coordinator.kill("SIGKILL");
          await exited;
        }
        try { process.kill(pid, 0); return "live"; } catch (error) { return error?.code === "ESRCH" ? "dead" : "unknown"; }
      },
    }).catch((error) => error);
    assert.match(String(result), new RegExp(`workflow already in progress \\(live process ids: ${writer}\\)`));
  } finally {
    if (writer !== null) { try { process.kill(writer, "SIGKILL"); } catch { /* gone */ } }
    await rm(root, treeRemoval);
  }
});

test("an owner record that never settles refuses instead of reclaiming, whatever its age", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-unsettled-"));
  try {
    const dead = [];
    for (let index = 0; index < 8; index += 1) dead.push(await exitedProcessId());
    const old = { created_at_ms: Date.now() - 6 * 3_600_000, heartbeat_at_ms: Date.now() - 5 * 3_600_000 };
    const lease = await plantWorkflowLease(root, { ...old, owner: { pid: dead[0], host: os.hostname(), writers: [], starting: 0, groups: true } });
    const record = path.join(root, `.portal/.workflow-lock-candidate-${lease.token}/owner.json`);
    let calls = 0;
    const refused = await withWorkflowLease(root, async () => "unexpected", {
      probeProcess: async () => {
        calls += 1;
        await writeFile(record, JSON.stringify({ ...lease, owner: { ...lease.owner, writers: [dead[1 + (calls % 7)]] } }));
        return "dead";
      },
    }).catch((error) => error);
    assert.match(String(refused), /workflow already in progress \(its owner record kept changing/);
  } finally { await rm(root, treeRemoval); }
});

test("a lease is kept when a writer's group cannot be proven stopped", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const scratch = await writerScratch(`
    import { spawn } from "node:child_process";
    import { writeFileSync } from "node:fs";
    spawn(process.execPath, ["-e", "const fs = require('node:fs'); setInterval(() => fs.writeFileSync('worker-tick', String(Date.now())), 25);"], { stdio: "ignore" }).unref();
    writeFileSync("astro-pid", String(process.pid));
    setTimeout(() => process.exit(0), 200);
  `);
  let group = null;
  try {
    const run = runWorkflow(scratch, { FAULT_GROUP_KILL: "1" });
    const code = await run.exited;
    group = Number(await readFile(path.join(scratch.root, "astro-pid"), "utf8"));
    assert.notEqual(code, 0);
    await readFile(path.join(scratch.root, ".portal/workflow.lock"));
    const refused = await withWorkflowLease(scratch.root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), new RegExp(`workflow already in progress \\(live process ids: group ${group}\\)`));
    process.kill(-group, "SIGKILL");
    await waitUntil(() => { try { process.kill(-group, 0); return false; } catch { return true; } });
    assert.equal(await withWorkflowLease(scratch.root, async () => "reclaimed"), "reclaimed");
  } finally {
    if (group !== null) { try { process.kill(-group, "SIGKILL"); } catch { /* gone */ } }
    await rm(scratch.root, treeRemoval);
  }
});

test("without process groups a gone writer leaves the lease undecidable", async () => {
  const dead = await exitedProcessId();
  const owner = { pid: dead, host: os.hostname(), writers: [dead], starting: 0, groups: false };
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-no-groups-"));
  try {
    await plantWorkflowLease(root, { owner });
    const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), /workflow already in progress \(its owner exited while starting a writer, or workers a writer left behind cannot be seen here/);
    await rm(root, treeRemoval);
    await mkdir(root, { recursive: true });
    await plantWorkflowLease(root, { created_at_ms: Date.now() - 6 * 3_600_000, heartbeat_at_ms: Date.now() - 5 * 3_600_000, owner });
    assert.equal(await withWorkflowLease(root, async () => "expired"), "expired");
    await rm(root, treeRemoval);
    await mkdir(root, { recursive: true });
    await plantWorkflowLease(root, { owner: { ...owner, writers: [] } });
    const { result } = await captureStderr(() => withWorkflowLease(root, async () => "idle"));
    assert.equal(result, "idle");
  } finally { await rm(root, treeRemoval); }
});

for (const [name, env] of [["with process groups", {}], ["without process groups", { FAULT_WIN32: "1" }]]) {
  test(`a writer whose lease record failed is stopped and confirmed, ${name}`, { skip: process.platform === "win32", timeout: 60_000 }, async () => {
    const scratch = await writerScratch("import { writeFileSync } from 'node:fs'; setInterval(() => writeFileSync('writer-tick', String(Date.now())), 25);");
    let writer = null;
    try {
      const run = runWorkflow(scratch, { ...env, FAULT_RECORD: "1" });
      const code = await run.exited;
      writer = Number(await readFile(path.join(scratch.root, "spawned-pid"), "utf8"));
      assert.notEqual(code, 0);
      assert.equal(processAlive(writer), false);
      if (env.FAULT_WIN32) {
        // Without groups the workers a writer left behind cannot be seen: the lease stays.
        const refused = await withWorkflowLease(scratch.root, async () => "unexpected").catch((error) => error);
        assert.match(String(refused), /workflow already in progress/);
      } else {
        assert.equal(await withWorkflowLease(scratch.root, async () => "free"), "free");
      }
    } finally {
      if (writer !== null) { try { process.kill(writer, "SIGKILL"); } catch { /* gone */ } }
      await rm(scratch.root, treeRemoval);
    }
  });
}

test("a displaced holder with an old heartbeat is kept while its owner lives", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-displaced-live-"));
  try {
    const dead = await exitedProcessId();
    await plantWorkflowLease(root, { owner: { pid: dead, host: os.hostname(), writers: [], starting: 0, groups: process.platform !== "win32" } });
    let swapped = false;
    let replacement = null;
    const refused = await withWorkflowLease(root, async () => "unexpected", {
      beforeClaimRetirement: async ({ reason }) => {
        if (reason !== "reclaim" || swapped) return;
        swapped = true;
        await rm(path.join(root, ".portal/workflow.lock"));
        replacement = await plantWorkflowLease(root, {
          created_at_ms: Date.now() - 6 * 3_600_000,
          heartbeat_at_ms: Date.now() - 5 * 3_600_000,
          owner: { pid: process.pid, host: os.hostname(), writers: [], starting: 0, groups: process.platform !== "win32" },
        });
      },
    }).catch((error) => error);
    assert.match(String(refused), new RegExp(`workflow already in progress \\(live process ids: ${process.pid}\\)`));
    assert.equal(JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8")).token, replacement.token);
  } finally { await rm(root, treeRemoval); }
});

test("a displaced holder whose heartbeat becomes durable during the probe is kept", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-displaced-heartbeat-"));
  let coordinator = null;
  try {
    const dead = await exitedProcessId();
    await plantWorkflowLease(root, { created_at_ms: Date.now(), heartbeat_at_ms: Date.now(), owner: { pid: dead, host: os.hostname(), writers: [], starting: 0, groups: true } });
    const script = path.join(root, "pending-heartbeat-owner.mjs");
    await writeFile(script, `
      import fsp from "node:fs/promises";
      import { syncBuiltinESMExports } from "node:module";
      const rename = fsp.rename;
      let hold = true;
      fsp.rename = async function (from, to) {
        if (hold && String(to).endsWith("/owner.json")) {
          hold = false;
          process.send("write-pending");
          await new Promise((resolve) => process.once("message", resolve));
        }
        return rename.call(fsp, from, to);
      };
      syncBuiltinESMExports();
      const realNow = Date.now;
      const interval = globalThis.setInterval;
      let beat;
      globalThis.setInterval = (callback, ms, ...args) => { if (ms === 30000) beat = callback; return interval(callback, ms, ...args); };
      const { withWorkflowLease } = await import(${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)});
      Date.now = () => realNow() - 5 * 3_600_000;
      await withWorkflowLease(process.argv[2], async (writers) => {
        Date.now = realNow;
        beat();
        await writers.forgetWriter(0);
        process.send("written");
        interval(() => {}, 1000);
        await new Promise(() => {});
      });
    `);
    let swapped = false;
    let probed = false;
    const refused = await withWorkflowLease(root, async () => "unexpected", {
      beforeClaimRetirement: async ({ reason }) => {
        if (reason !== "reclaim" || swapped) return;
        swapped = true;
        await rm(path.join(root, ".portal/workflow.lock"));
        coordinator = spawn(process.execPath, [script, root], { stdio: ["ignore", "ignore", "inherit", "ipc"] });
        const [message] = await once(coordinator, "message");
        assert.equal(message, "write-pending");
      },
      probeProcess: async (pid) => {
        if (coordinator && pid === coordinator.pid) {
          if (!probed) {
            probed = true;
            const written = once(coordinator, "message");
            coordinator.send("commit");
            assert.equal((await written)[0], "written");
          }
          return "unknown";
        }
        try { process.kill(pid, 0); return "live"; } catch (error) { return error?.code === "ESRCH" ? "dead" : "unknown"; }
      },
    }).catch((error) => error);
    assert.match(String(refused), /workflow already in progress/);
    assert.equal(processAlive(coordinator.pid), true);
    await readFile(path.join(root, ".portal/workflow.lock"));
  } finally {
    if (coordinator !== null) coordinator.kill("SIGKILL");
    await rm(root, treeRemoval);
  }
});

async function startIdleCoordinator(root, writeTicks = false) {
  const script = path.join(root, "idle-coordinator.mjs");
  await writeFile(script, `
    import { writeFileSync } from "node:fs";
    import { withWorkflowLease } from ${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)};
    await withWorkflowLease(process.argv[2], async () => {
      process.send("ready");
      setInterval(() => ${writeTicks ? 'writeFileSync(process.argv[2] + "/tick", String(Date.now()))' : "{}"}, 25);
      await new Promise(() => {});
    });
  `);
  const coordinator = spawn(process.execPath, [script, root], { stdio: ["ignore", "ignore", "inherit", "ipc"] });
  await once(coordinator, "message");
  return coordinator;
}

test("a read error on a displaced holder's record keeps the holder and its claim", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-displaced-eio-"));
  let coordinator = null;
  const fsp = (await import("node:fs/promises")).default;
  const realOpen = fsp.open;
  const { syncBuiltinESMExports } = await import("node:module");
  try {
    const dead = await exitedProcessId();
    await plantWorkflowLease(root, { created_at_ms: Date.now(), heartbeat_at_ms: Date.now(), owner: { pid: dead, host: os.hostname(), writers: [], starting: 0, groups: true } });
    let swapped = false;
    let probed = false;
    let armed = false;
    let target = null;
    let injected = false;
    fsp.open = async function (file, ...args) {
      if (armed && String(file) === target) { armed = false; injected = true; throw Object.assign(new Error("injected EIO on candidate reread"), { code: "EIO" }); }
      return realOpen.call(fsp, file, ...args);
    };
    syncBuiltinESMExports();
    const first = await withWorkflowLease(root, async () => "unexpected", {
      beforeClaimRetirement: async ({ reason }) => {
        if (reason !== "reclaim" || swapped) return;
        swapped = true;
        await rm(path.join(root, ".portal/workflow.lock"));
        coordinator = await startIdleCoordinator(root);
        const lease = JSON.parse(await readFile(path.join(root, ".portal/workflow.lock"), "utf8"));
        target = path.join(root, ".portal", `.workflow-lock-candidate-${lease.token}`, "owner.json");
      },
      probeProcess: async (pid) => {
        if (coordinator && pid === coordinator.pid) { if (!probed) { probed = true; armed = true; } return "unknown"; }
        try { process.kill(pid, 0); return "live"; } catch (error) { return error?.code === "ESRCH" ? "dead" : "unknown"; }
      },
    }).catch((error) => error);
    fsp.open = realOpen;
    syncBuiltinESMExports();
    assert.equal(injected, true);
    assert.notEqual(first, "unexpected");
    assert.equal(processAlive(coordinator.pid), true);
    const next = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(next), /workflow already in progress/);
  } finally {
    fsp.open = realOpen;
    syncBuiltinESMExports();
    if (coordinator !== null) coordinator.kill("SIGKILL");
    await rm(root, treeRemoval);
  }
});

test("a reclaimer that exits after moving a live holder's claim does not lose that holder", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-displaced-crash-"));
  let coordinator = null;
  try {
    const dead = await exitedProcessId();
    await plantWorkflowLease(root, { created_at_ms: Date.now(), heartbeat_at_ms: Date.now(), owner: { pid: dead, host: os.hostname(), writers: [], starting: 0, groups: true } });
    let swapped = false;
    const stopped = await withWorkflowLease(root, async () => "unexpected", {
      beforeClaimRetirement: async ({ reason }) => {
        if (reason !== "reclaim" || swapped) return;
        swapped = true;
        await rm(path.join(root, ".portal/workflow.lock"));
        coordinator = await startIdleCoordinator(root, true);
      },
      afterClaimMoved: async ({ reason }) => { if (reason === "reclaim") throw new Error("simulated reclaimer exit after moving the replacement claim"); },
    }).catch((error) => error);
    assert.match(String(stopped), /simulated reclaimer exit/);
    // Past the incomplete-candidate threshold, so cleanup would act on the live holder's candidate.
    await new Promise((resolve) => setTimeout(resolve, 6100));
    const refused = await withWorkflowLease(root, async () => "unexpected").catch((error) => error);
    assert.match(String(refused), new RegExp(`workflow already in progress \\(live process ids: ${coordinator.pid}\\)`));
    await assertTicking(path.join(root, "tick"));
  } finally {
    if (coordinator !== null) coordinator.kill("SIGKILL");
    await rm(root, treeRemoval);
  }
});

test("a heartbeat refreshed after the first read keeps an undecidable lease", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-workflow-heartbeat-race-"));
  const script = path.join(root, "refreshing-owner.mjs");
  let coordinator = null;
  try {
    await writeFile(script, `
      import { withWorkflowLease } from ${JSON.stringify(pathToFileURL(path.join(import.meta.dirname, "../scripts/publication.mjs")).href)};
      const realNow = Date.now;
      const interval = globalThis.setInterval;
      let beat;
      globalThis.setInterval = (callback, ms, ...args) => { if (ms === 30000) beat = callback; return interval(callback, ms, ...args); };
      Date.now = () => realNow() - 5 * 3_600_000;
      await withWorkflowLease(process.argv[2], async (writers) => {
        Date.now = realNow;
        process.send("ready");
        await new Promise((resolve) => process.once("message", resolve));
        beat();
        await writers.forgetWriter(0);
        process.send("refreshed");
        interval(() => {}, 1000);
        await new Promise(() => {});
      });
    `);
    coordinator = spawn(process.execPath, [script, root], { stdio: ["ignore", "ignore", "ignore", "ipc"] });
    await new Promise((resolve) => coordinator.once("message", resolve));
    let first = true;
    const refused = await withWorkflowLease(root, async () => "unexpected", {
      probeProcess: async () => {
        if (first) {
          first = false;
          const refreshed = new Promise((resolve) => coordinator.once("message", resolve));
          coordinator.send("beat");
          await refreshed;
        }
        return "unknown";
      },
    }).catch((error) => error);
    assert.match(String(refused), /workflow already in progress/);
    assert.equal(processAlive(coordinator.pid), true);
  } finally {
    if (coordinator !== null) coordinator.kill("SIGKILL");
    await rm(root, treeRemoval);
  }
});

for (const [name, astro, env, expectNonzero] of [
  ["after a normal exit", "import { spawn } from 'node:child_process'; spawn(process.execPath, ['-e', \"const fs = require('node:fs'); fs.writeFileSync('descendant-pid', String(process.pid)); setInterval(() => fs.writeFileSync('tick', String(Date.now())), 25);\"], { stdio: 'ignore' }).unref(); setTimeout(() => process.exit(0), 300);", {}, false],
  ["after an unrecordable writer is stopped", "import { spawn } from 'node:child_process'; spawn(process.execPath, ['-e', \"const fs = require('node:fs'); fs.writeFileSync('descendant-pid', String(process.pid)); setInterval(() => fs.writeFileSync('tick', String(Date.now())), 25);\"], { stdio: 'ignore' }).unref(); setInterval(() => {}, 1000);", { FAULT_RECORD: "1", FAULT_RECORD_DELAY: "1500" }, true],
]) {
  test(`without process groups the lease is kept with a surviving descendant, ${name}`, { skip: process.platform === "win32", timeout: 60_000 }, async () => {
    const scratch = await writerScratch(astro);
    let descendant = null;
    try {
      const run = runWorkflow(scratch, { ...env, FAULT_WIN32: "1" });
      const code = await run.exited;
      descendant = Number(await readFile(path.join(scratch.root, "descendant-pid"), "utf8"));
      if (expectNonzero) assert.notEqual(code, 0); else assert.equal(code, 0);
      assert.equal(processAlive(descendant), true);
      await readFile(path.join(scratch.root, ".portal/workflow.lock"));
      const refused = await withWorkflowLease(scratch.root, async () => "unexpected").catch((error) => error);
      assert.match(String(refused), /workflow already in progress/);
    } finally {
      if (descendant !== null) { try { process.kill(descendant, "SIGKILL"); } catch { /* gone */ } }
      await rm(scratch.root, treeRemoval);
    }
  });
}

test("changed portal scripts and tests match their starter copies", { skip: !existsSync(new URL("../../assets/docs-portal/starter/", import.meta.url)) }, async () => {
  const here = new URL("../", import.meta.url);
  const starter = new URL("../../assets/docs-portal/starter/", import.meta.url);
  for (const file of ["scripts/publication.mjs", "scripts/workflow.mjs", "scripts/child-lifecycle.mjs", "tests/adapter.test.mjs"]) {
    assert.deepEqual(await readFile(new URL(file, here)), await readFile(new URL(file, starter)), file);
  }
});

test("workflow interruption reaches the child and releases its lease", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await selfContainedPortalFixture();
  try {
    const astro = path.join(root, "node_modules/astro/bin/astro.mjs");
    await mkdir(path.dirname(astro), { recursive: true });
    await writeFile(astro, `
      import { writeFileSync } from "node:fs";
      import path from "node:path";
      process.on("SIGTERM", () => {
        writeFileSync(path.join(process.cwd(), ".child-signal"), "SIGTERM\\n");
        setTimeout(() => process.exit(0), 25);
      });
      // Publish readiness only after the handler is set, so a signal that
      // follows the mark always reaches it.
      writeFileSync(path.join(process.cwd(), ".child-ready"), "ready\\n");
      setInterval(() => {}, 1000);
    `);
    const child = spawn(process.execPath, [path.join(root, "scripts/workflow.mjs"), "preview"], { cwd: root, stdio: "ignore" });
    await waitUntil(async () => Promise.all([
      readFile(path.join(root, ".portal/workflow.lock")),
      readFile(path.join(root, ".child-ready")),
    ]).then(() => true, () => false));
    child.kill("SIGTERM");
    const outcome = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code, signal) => resolve({ code, signal }));
    });
    assert.deepEqual(outcome, { code: null, signal: "SIGTERM" });
    assert.equal(await readFile(path.join(root, ".child-signal"), "utf8"), "SIGTERM\n");
    await assert.rejects(readFile(path.join(root, ".portal/workflow.lock")), /ENOENT/);
  } finally { await rm(root, treeRemoval); }
});

test("direct browser lifecycle interruption closes resources and releases its lease", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await selfContainedPortalFixture();
  try {
    const runner = path.join(root, "browser-lifecycle-fixture.mjs");
    await writeFile(runner, `
      import { spawn } from "node:child_process";
      import { appendFile, writeFile } from "node:fs/promises";
      import path from "node:path";
      import { withSignalAwareChildLifecycle } from "./scripts/child-lifecycle.mjs";
      import { withWorkflowLease } from "./scripts/publication.mjs";
      const root = process.cwd();
      await withSignalAwareChildLifecycle((lifecycle) => withWorkflowLease(root, async () => {
        const preview = spawn(process.execPath, ["-e", "process.on('SIGTERM',()=>process.exit(0));setInterval(()=>{},1000)"], { stdio: "ignore" });
        lifecycle.trackChild(preview);
        let cleanupRuns = 0;
        lifecycle.addCleanup(async () => {
          cleanupRuns += 1;
          await writeFile(path.join(root, ".browser-cleanup-count"), String(cleanupRuns) + "\\n");
          await appendFile(path.join(root, ".browser-cleanup-order"), "cleanup-start\\n");
          await new Promise((resolve) => setTimeout(resolve, 150));
          await appendFile(path.join(root, ".browser-cleanup-order"), "cleanup-end\\n");
        });
        await writeFile(path.join(root, ".browser-ready"), "ready\\n");
        await lifecycle.wait(new Promise(() => {}));
      }));
    `);
    const child = spawn(process.execPath, [runner], { cwd: root, stdio: "ignore" });
    await waitUntil(async () => Promise.all([
      readFile(path.join(root, ".portal/workflow.lock")),
      readFile(path.join(root, ".browser-ready")),
    ]).then(() => true, () => false));
    const exited = new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code, signal) => resolve({ code, signal }));
    });
    child.kill("SIGTERM");
    // The second signal waits for the child's own mark that the first one
    // arrived: sent by the clock, both can be pending at once on a busy
    // machine, and the system then delivers the lower number, SIGINT, first.
    await waitUntil(() => readFile(path.join(root, ".browser-cleanup-order"), "utf8").then((text) => text.includes("cleanup-start"), () => false));
    child.kill("SIGINT");
    const outcome = await exited;
    assert.deepEqual(outcome, { code: null, signal: "SIGTERM" });
    assert.equal(await readFile(path.join(root, ".browser-cleanup-count"), "utf8"), "1\n");
    assert.equal(await readFile(path.join(root, ".browser-cleanup-order"), "utf8"), "cleanup-start\ncleanup-end\n");
    await assert.rejects(readFile(path.join(root, ".portal/workflow.lock")), /ENOENT/);
  } finally { await rm(root, treeRemoval); }
});

test("child cleanup forces a stubborn process after its listener closes", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-stubborn-child-"));
  const child = spawn(process.execPath, ["-e", `
    const { writeFileSync } = require("node:fs");
    const net = require("node:net");
    const path = require("node:path");
    const root = process.cwd();
    const server = net.createServer(() => {});
    server.listen(0, "127.0.0.1", () => writeFileSync(path.join(root, ".stubborn-ready"), "ready\\n"));
    process.on("SIGTERM", () => server.close(() => writeFileSync(path.join(root, ".listener-closed"), "closed\\n")));
    setInterval(() => {}, 1_000);
  `], { cwd: root, stdio: "ignore" });
  try {
    await waitUntil(() => readFile(path.join(root, ".stubborn-ready")).then(() => true, () => false));
    await stopChild(child, "SIGTERM", { graceMs: 250 });
    assert.equal(child.signalCode, "SIGKILL");
    assert.equal(await readFile(path.join(root, ".listener-closed"), "utf8"), "closed\n");
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    await new Promise((resolve) => child.exitCode !== null || child.signalCode !== null ? resolve() : child.once("exit", resolve));
    await rm(root, treeRemoval);
  }
});

test("child cleanup rejects kill failure without exit proof", async () => {
  class FailedKillChild extends EventEmitter {
    pid = 42;
    exitCode = null;
    signalCode = null;
    kill() { return false; }
  }
  await assert.rejects(
    stopChild(new FailedKillChild(), "SIGTERM", { graceMs: 10 }),
    /SIGTERM returned false; SIGKILL returned false/,
  );
});

test("child cleanup contains asynchronous kill errors", async () => {
  class AsyncKillErrorChild extends EventEmitter {
    pid = 45;
    exitCode = null;
    signalCode = null;
    kill(signal) {
      queueMicrotask(() => this.emit("error", new Error(`${signal} denied`)));
      return true;
    }
  }
  await assert.rejects(
    stopChild(new AsyncKillErrorChild(), "SIGTERM", { graceMs: 10 }),
    /child emitted error: SIGTERM denied; SIGKILL denied/,
  );
});

test("child cleanup reports synchronous kill exceptions", async () => {
  class ThrowingKillChild extends EventEmitter {
    pid = 46;
    exitCode = null;
    signalCode = null;
    kill(signal) { throw new Error(`${signal} refused`); }
  }
  await assert.rejects(
    stopChild(new ThrowingKillChild(), "SIGTERM", { graceMs: 10 }),
    /SIGTERM threw SIGTERM refused; SIGKILL threw SIGKILL refused/,
  );
});

test("child cleanup rejects an ambiguous exit event", async () => {
  class AmbiguousExitChild extends EventEmitter {
    pid = 43;
    exitCode = null;
    signalCode = null;
    kill() {
      queueMicrotask(() => this.emit("exit", null, null));
      return true;
    }
  }
  await assert.rejects(
    stopChild(new AmbiguousExitChild(), "SIGTERM", { graceMs: 10 }),
    /exit event without a code or signal was not accepted as proof/,
  );
});

test("lifecycle drains a delayed acquisition before re-signalling", { skip: process.platform === "win32", timeout: 60_000 }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-delayed-acquire-"));
  try {
    const runner = path.join(root, "delayed-acquire.mjs");
    await writeFile(runner, `
      import { appendFile, writeFile } from "node:fs/promises";
      import path from "node:path";
      import { withSignalAwareChildLifecycle } from ${JSON.stringify(new URL("../scripts/child-lifecycle.mjs", import.meta.url).href)};
      const root = process.cwd();
      let cleanupRuns = 0;
      await withSignalAwareChildLifecycle(async (lifecycle) => {
        const resource = new Promise((resolve) => setTimeout(async () => {
          await appendFile(path.join(root, ".acquire-order"), "acquired\\n");
          resolve({ id: "resource" });
        }, 150));
        const acquisition = lifecycle.acquire(resource, async ({ id }) => {
          cleanupRuns += 1;
          await appendFile(path.join(root, ".acquire-order"), "cleanup-" + id + "\\n");
          await writeFile(path.join(root, ".acquire-cleanup-count"), String(cleanupRuns) + "\\n");
        });
        // Attach the rejection handler before publishing readiness. SIGTERM
        // can arrive while the ready-file write is still completing.
        await Promise.all([acquisition, writeFile(path.join(root, ".acquire-ready"), "ready\\n")]);
      });
    `);
    const child = spawn(process.execPath, [runner], { cwd: root, stdio: "ignore" });
    await waitUntil(() => readFile(path.join(root, ".acquire-ready")).then(() => true, () => false));
    child.kill("SIGTERM");
    const outcome = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code, signal) => resolve({ code, signal }));
    });
    assert.deepEqual(outcome, { code: null, signal: "SIGTERM" });
    assert.equal(await readFile(path.join(root, ".acquire-cleanup-count"), "utf8"), "1\n");
    assert.equal(await readFile(path.join(root, ".acquire-order"), "utf8"), "acquired\ncleanup-resource\n");
  } finally { await rm(root, treeRemoval); }
});

test("a stale publication lease is replaced before recovery and publication", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-stale-lease-"));
  try {
    const stale = Date.now() - 31 * 60 * 1000;
    await mkdir(path.join(root, ".portal/publish.lock"), { recursive: true });
    await writeFile(path.join(root, ".portal/publish.lock/owner.json"), JSON.stringify({
      schema_version: 1, token: "b".repeat(48), created_at_ms: stale, heartbeat_at_ms: stale,
    }));
    await publishOwnedCorpus(root, [
      { live: "public", preserveUnknown: true, files: new Map([["llms.txt", "recovered"]]) },
    ]);
    assert.equal(await readFile(path.join(root, "public/llms.txt"), "utf8"), "recovered");
    await assert.rejects(readFile(path.join(root, ".portal/publish.lock/owner.json")), /ENOENT/);
  } finally { await rm(root, treeRemoval); }
});

test("unknown symlinks are refused instead of copied into a staged corpus", { skip: process.platform === "win32" }, async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-symlink-"));
  try {
    await mkdir(path.join(root, "public"), { recursive: true });
    await writeFile(path.join(root, "outside.txt"), "outside");
    const { symlink } = await import("node:fs/promises");
    await symlink(path.join(root, "outside.txt"), path.join(root, "public/linked.txt"));
    await assert.rejects(publishOwnedCorpus(root, [
      { live: "public", preserveUnknown: true, files: new Map([["llms.txt", "new"]]) },
    ]), /symlink refused/);
    assert.equal(await readFile(path.join(root, "outside.txt"), "utf8"), "outside");
  } finally { await rm(root, treeRemoval); }
});

test("preserved unknown files fail closed on growth and swap-to-secret races", { skip: process.platform === "win32" }, async () => {
  const { rename, symlink } = await import("node:fs/promises");
  for (const race of ["growth", "swap"]) {
    const root = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-preserve-${race}-`));
    try {
      await mkdir(path.join(root, "public"));
      const preserved = path.join(root, "public/keep.txt");
      const secret = path.join(root, "secret.txt");
      await writeFile(preserved, "safe");
      await writeFile(secret, "DO-NOT-PUBLISH");
      await assert.rejects(publishOwnedCorpus(root, [
        { live: "public", preserveUnknown: true, files: new Map([["llms.txt", "new"]]) },
      ], { testHooks: { afterPreservedOpen: async (source) => {
        if (source !== preserved) return;
        if (race === "growth") await writeFile(source, "safe-but-changed");
        else {
          await rename(source, `${source}.opened`);
          await symlink(secret, source);
        }
      } } }), /changed while it was being read/);
      await assert.rejects(readFile(path.join(root, "public/llms.txt")), /ENOENT/);
    } finally { await rm(root, treeRemoval); }
  }
});

test("symlinked corpus roots and unsafe ownership inventories fail closed", { skip: process.platform === "win32" }, async () => {
  const { symlink } = await import("node:fs/promises");
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-root-symlink-"));
  try {
    await mkdir(path.join(root, "outside"));
    await writeFile(path.join(root, "outside/sentinel.txt"), "outside");
    await symlink(path.join(root, "outside"), path.join(root, "public"));
    await assert.rejects(publishOwnedCorpus(root, [{ live: "public", preserveUnknown: true, files: new Map([["llms.txt", "new"]]) }]), /root is not a regular directory/);
    assert.equal(await readFile(path.join(root, "outside/sentinel.txt"), "utf8"), "outside");
  } finally { await rm(root, treeRemoval); }

  for (const inventory of [
    { schema_version: 1, files: [], extra: true },
    { schema_version: 1, files: Array.from({ length: 10_001 }, (_, index) => `x-${index}`) },
  ]) {
    const owned = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-inventory-"));
    try {
      await mkdir(path.join(owned, "public"));
      await writeFile(path.join(owned, "public/.codeflow-generated.json"), JSON.stringify(inventory));
      await assert.rejects(publishOwnedCorpus(owned, [{ live: "public", preserveUnknown: true, files: new Map([["llms.txt", "new"]]) }]), /invalid generated ownership inventory/);
    } finally { await rm(owned, treeRemoval); }
  }
});

test("built artifact evidence is deterministic and bounded", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-artifacts-"));
  try {
    await mkdir(path.join(root, "nested/deeper"), { recursive: true });
    await writeFile(path.join(root, "z.txt"), "z");
    await writeFile(path.join(root, "nested/a.txt"), "a");
    await writeFile(path.join(root, "nested/deeper/b.txt"), "b");
    assert.deepEqual(await collectBuiltArtifacts(root), [
      { path: "dist/nested/a.txt", sha256: sha256("a") },
      { path: "dist/nested/deeper/b.txt", sha256: sha256("b") },
      { path: "dist/z.txt", sha256: sha256("z") },
    ]);
    await assert.rejects(collectBuiltArtifacts(root, { maximumFiles: 1 }), /count exceeds/);
    await assert.rejects(collectBuiltArtifacts(root, { maximumEntries: 2 }), /entry count exceeds/);
    await assert.rejects(collectBuiltArtifacts(root, { maximumTotalBytes: 1 }), /corpus exceeds/);
    await assert.rejects(collectBuiltArtifacts(root, { maximumDepth: 1 }), /depth exceeds/);
  } finally { await rm(root, treeRemoval); }
});

test("tool output traversal uses one global total-entry budget", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-tool-output-budget-"));
  try {
    await mkdir(path.join(root, "one/nested"), { recursive: true });
    await mkdir(path.join(root, "two"));
    await writeFile(path.join(root, "two/file.txt"), "x");
    await assert.rejects(assertToolOutputRoots(root, ["one", "two"], 1), /total entries/);
  } finally { await rm(root, treeRemoval); }
});

// A trace over its cap is a failed artifact recorded beside intact results,
// not a throw that loses a long run's results; a file that would take the
// evidence past its aggregate cap, and files past the count, fail the same way.
test("browser evidence keeps its results and records an oversized artifact as failed", async () => {
  const output = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-browser-evidence-"));
  try {
    await writeFile(path.join(output, "chromium-mobile.png"), "p".repeat(100));
    await writeFile(path.join(output, "firefox-trace.zip"), "t".repeat(2048));
    await writeFile(path.join(output, "webkit-mobile.png"), "w".repeat(950));
    await writeFile(path.join(output, "zz-extra.png"), "z");
    const results = [{ engine: "chromium", status: "passed", checks: ["figure-gate"] }, { engine: "firefox", status: "failed", error: "rule 8" }];
    const evidence = { schema_version: 1, run_id: "local", results, artifacts: null, teardown_verified: true };
    const artifacts = await writeBrowserEvidence(output, evidence, { artifactBytes: 1024, totalBytes: 4096 + 1000, resultsBytes: 4096, count: 4 });
    const written = JSON.parse(await readFile(path.join(output, "results.json"), "utf8"));
    assert.deepEqual(written.results, results);
    assert.deepEqual(written.artifacts, artifacts);
    assert.deepEqual(artifacts.map(({ file, status }) => [file, status ?? "recorded"]), [
      ["chromium-mobile.png", "recorded"], ["firefox-trace.zip", "failed"], ["webkit-mobile.png", "failed"], [null, "failed"],
    ]);
    assert.equal(artifacts[0].bytes, 100);
    assert.match(artifacts[0].sha256, /^[0-9a-f]{64}$/);
    assert.match(artifacts[1].error, /2048 bytes is over the 1024 byte artifact cap/);
    assert.match(artifacts[2].error, /950 bytes would take the evidence past its 1000 byte cap/);
    assert.match(artifacts[3].error, /1 more files past the 3 artifact limit/);
    assert.deepEqual((await readdir(output)).sort(), ["chromium-mobile.png", "firefox-trace.zip", "results.json", "webkit-mobile.png", "zz-extra.png"]);
  } finally { await rm(output, treeRemoval); }
});

test("streamed browser artifact hashes reject growth and path replacement races", { skip: process.platform === "win32" }, async () => {
  const { symlink } = await import("node:fs/promises");
  for (const race of ["growth", "swap"]) {
    const root = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-browser-hash-${race}-`));
    try {
      const artifact = path.join(root, "trace.zip");
      const secret = path.join(root, "secret.txt");
      await writeFile(artifact, "stable");
      await writeFile(secret, "secret");
      await assert.rejects(hashBoundedRegularFile(artifact, 64, "browser evidence artifact", {
        afterOpen: async () => {
          if (race === "growth") await writeFile(artifact, "stable-but-changed");
          else {
            await rename(artifact, `${artifact}.opened`);
            await symlink(secret, artifact);
          }
        },
      }), /changed while it was being read/);
    } finally { await rm(root, treeRemoval); }
  }
});

test("Git snapshot reads scale by corpus phase and disable configured fsmonitor execution", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-git-snapshot-"));
  try {
    await mkdir(path.join(root, "docs"));
    for (let index = 0; index < 256; index += 1) {
      await writeFile(path.join(root, `docs/page-${String(index).padStart(3, "0")}.md`), `# Page ${index}\n`);
    }
    git(root, ["init", "-q"]);
    git(root, ["config", "user.email", "portal-tests@codeflow.invalid"]);
    git(root, ["config", "user.name", "CodeFlow portal tests"]);
    commitFixture(root, "large snapshot fixture");
    const sentinel = path.join(root, "fsmonitor-ran");
    const monitor = path.join(root, "monitor.sh");
    await writeFile(monitor, `#!/bin/sh\nprintf ran > "${sentinel}"\n`);
    await chmod(monitor, 0o755);
    git(root, ["config", "core.fsmonitor", monitor]);
    const commands = [];
    const snapshot = new GitSnapshot(root, { onCommand: (args) => commands.push(args[0]) });
    const commit = snapshot.resolveHead();
    snapshot.loadInventory(commit);
    const records = snapshot.requireDirectory("docs", "source_root");
    const blobs = snapshot.readBlobs(records, { perObjectBytes: 1024, totalBytes: 512 * 1024, label: "fixture corpus" });
    snapshot.assertClean(["docs"]);
    assert.equal(blobs.size, 256);
    assert.deepEqual(commands, ["rev-parse", "ls-tree", "cat-file", "status"]);
    await assert.rejects(readFile(sentinel), /ENOENT/);
  } finally { await rm(root, treeRemoval); }
});

test("Git snapshot accepts native SHA-256 object identities", async (context) => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-sha256-"));
  try {
    const initialized = spawnSync("git", ["-C", root, "init", "-q", "--object-format=sha256"], { encoding: "utf8" });
    if (initialized.status !== 0) return context.skip("installed Git does not support SHA-256 repositories");
    git(root, ["config", "user.email", "portal-tests@codeflow.invalid"]);
    git(root, ["config", "user.name", "CodeFlow portal tests"]);
    await writeFile(path.join(root, "page.md"), "# SHA-256\n");
    commitFixture(root, "sha256 fixture");
    const snapshot = new GitSnapshot(root);
    const commit = snapshot.resolveHead();
    assert.equal(commit.length, 64);
    snapshot.loadInventory(commit);
    const record = snapshot.requireRegular("page.md", ["100644"], "fixture");
    assert.equal(snapshot.readBlobs([record], { perObjectBytes: 1024, totalBytes: 1024, label: "fixture" }).get("page.md").toString(), "# SHA-256\n");
  } finally { await rm(root, treeRemoval); }
});

test("Git snapshot child environments exclude inherited credentials and injection controls", () => {
  const environment = hardenedGitEnvironment({
    PATH: "/safe/bin",
    TMPDIR: "/safe/tmp",
    AWS_SECRET_ACCESS_KEY: "aws-canary",
    OPENAI_API_KEY: "openai-canary",
    ANTHROPIC_API_KEY: "anthropic-canary",
    GIT_CONFIG_COUNT: "1",
    GIT_CONFIG_KEY_0: "core.fsmonitor",
    GIT_CONFIG_VALUE_0: "/tmp/attacker",
    LD_PRELOAD: "/tmp/inject.so",
  });
  assert.equal(environment.PATH, "/safe/bin");
  assert.equal(environment.TMPDIR, "/safe/tmp");
  for (const key of ["AWS_SECRET_ACCESS_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0", "LD_PRELOAD"]) {
    assert.equal(key in environment, false, `${key} escaped the child-environment allowlist`);
  }
});

test("Firefox on macOS starts with a data folder of its own, which goes when it ends", async () => {
  const seen = [];
  const engine = (fails) => ({
    launch: async ({ headless, env }) => {
      seen.push({ headless, env, files: await readdir(env.MOZ_APP_DATA) });
      if (fails) throw new Error("no start");
      return { close: async () => {} };
    },
  });
  const { close } = await launchEngine("firefox", engine(false), "darwin");
  const [{ headless, env, files }] = seen;
  assert.deepEqual({ headless, files }, { headless: true, files: [] });
  assert.equal(env.MOZ_LOCAL_APP_DATA, env.MOZ_APP_DATA);
  assert.equal(path.dirname(env.MOZ_APP_DATA), os.tmpdir());
  await close();
  await assert.rejects(readdir(env.MOZ_APP_DATA), { code: "ENOENT" });
  await assert.rejects(launchEngine("firefox", engine(true), "darwin"), /no start/);
  await assert.rejects(readdir(seen[1].env.MOZ_APP_DATA), { code: "ENOENT" });
  // No other start gets the two names, and neither comes from the shell.
  for (const [name, platform] of [["firefox", "linux"], ["webkit", "darwin"], ["chromium", "darwin"]]) {
    assert.deepEqual(browserEnvironment(name, "/data", platform), hardenedChildEnvironment(), `${name} on ${platform}`);
  }
  assert.equal("MOZ_APP_DATA" in hardenedChildEnvironment({ PATH: "/safe/bin", MOZ_APP_DATA: "/inherited" }), false);
});

test("every portal check that starts Firefox gives it that folder", async () => {
  for (const name of ["browser-keyboard.test.mjs", "figure-gate.test.mjs", "figure-rules-browser.test.mjs"]) {
    const source = await readFile(new URL(name, import.meta.url), "utf8");
    assert.ok(source.includes("await launchEngine("), name);
    assert.equal(/engine\.launch\(/u.test(source), false, `${name} starts an engine past launchEngine`);
  }
  const verifier = await readFile(new URL("../scripts/browser-verify.mjs", import.meta.url), "utf8");
  assert.ok(verifier.includes("env: browserEnvironment(name, data),"), "browser-verify.mjs");
});

test("Chromium starts with its protection, whatever a caller asks for", async () => {
  const seen = [];
  const engine = {
    launch: async (options) => { seen.push(options); return "browser"; },
    launchPersistentContext: async (profile, options) => { seen.push({ profile, ...options }); return "context"; },
  };
  assert.equal(await startBrowser("chromium", engine, { chromiumSandbox: null }), "browser");
  assert.equal(await startBrowserProfile("chromium", engine, "/profile", { colorScheme: "dark" }), "context");
  for (const name of ["firefox", "webkit"]) await startBrowser(name, engine);
  const env = hardenedChildEnvironment();
  assert.deepEqual(seen, [
    { headless: true, env, chromiumSandbox: true },
    { profile: "/profile", headless: true, env, colorScheme: "dark", chromiumSandbox: true },
    { headless: true, env },
    { headless: true, env },
  ]);
});

test("a machine that refuses the protection gives a part that did not run, never a second start", async () => {
  let starts = 0;
  const refusing = (message) => ({ launch: async () => { starts += 1; throw new Error(message); } });
  for (const message of [
    "browserType.launch: Target page, context or browser has been closed\nBrowser logs:\n\nChromium sandboxing failed!\n====",
    "[0101/000000.1:FATAL:zygote_host_impl_linux.cc:128] No usable sandbox! If you are running on Ubuntu 23.10+",
    "[1:1:FATAL:zygote_host_impl_linux.cc:207] Check failed: . : Failed to move to new namespace: Operation not permitted",
  ]) {
    starts = 0;
    await assert.rejects(launchEngine("chromium", refusing(message)), (error) => isNotRun(error) && error.message === NOT_RUN && error.cause.message === message);
    assert.equal(starts, 1, message);
  }
  // Another start failure, and any failure of another engine, stays a failure.
  for (const [name, message] of [["chromium", "browserType.launch: Timeout 180000ms exceeded."], ["firefox", "No usable sandbox!"]]) {
    await assert.rejects(startBrowser(name, refusing(message)), (error) => !isNotRun(error) && error.message === message);
  }

  const skipped = [];
  const context = { skip: (reason) => skipped.push(reason) };
  await browserPart(() => startBrowser("chromium", refusing("No usable sandbox!")))(context);
  assert.deepEqual(skipped, [NOT_RUN]);
  await assert.rejects(browserPart(() => startBrowser("chromium", refusing("no start")))(context), /no start/);
  assert.equal(skipped.length, 1);

  const passed = { engine: "firefox", status: "passed" };
  const notRun = { engine: "chromium", status: "not run", reason: NOT_RUN };
  assert.deepEqual(verificationOutcome([passed, passed]), { failed: false, notRun: 0, line: "portal browser verification passed" });
  assert.deepEqual(verificationOutcome([notRun, passed]), {
    failed: false,
    notRun: 1,
    line: `portal browser verification is not complete, 1 passed, 1 not run (chromium: ${NOT_RUN})`,
  });
  assert.equal(verificationOutcome([notRun, { engine: "webkit", status: "failed" }]).failed, true);
  assert.equal(verificationOutcome([]).failed, true);
  assert.ok(![0, 1].includes(NOT_RUN_EXIT));
});

test("all portal child classes execute without inherited provider secrets", () => {
  const environment = hardenedChildEnvironment({
    PATH: process.env.PATH,
    HOME: "/safe/home",
    TMPDIR: "/safe/tmp",
    LANG: "C.UTF-8",
    AWS_SECRET_ACCESS_KEY: "aws-canary",
    AZURE_CLIENT_SECRET: "azure-canary",
    GOOGLE_APPLICATION_CREDENTIALS: "/secret/google.json",
    OPENAI_API_KEY: "openai-canary",
    ANTHROPIC_API_KEY: "anthropic-canary",
    NPM_TOKEN: "npm-canary",
    npm_execpath: "/trusted/npm-cli.js",
    NODE_OPTIONS: "--require=/tmp/inject.cjs",
    NODE_PATH: "/tmp/inject-modules",
    LD_PRELOAD: "/tmp/inject.so",
    DYLD_INSERT_LIBRARIES: "/tmp/inject.dylib",
  }, { BROWSER: "none" });
  assert.equal(environment.HOME, "/safe/home");
  assert.equal(environment.BROWSER, "none");
  assert.throws(() => hardenedChildEnvironment({ PATH: "/safe/bin" }, { OPENAI_API_KEY: "override" }), /override is not allowed/);

  const keys = [
    "AWS_SECRET_ACCESS_KEY",
    "AZURE_CLIENT_SECRET",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "NPM_TOKEN",
    "npm_execpath",
    "NODE_OPTIONS",
    "NODE_PATH",
    "LD_PRELOAD",
    "DYLD_INSERT_LIBRARIES",
  ];
  const probe = spawnSync(process.execPath, ["-e", `process.stdout.write(JSON.stringify(${JSON.stringify(keys)}.filter((key) => key in process.env)))`], {
    encoding: "utf8",
    env: environment,
  });
  assert.equal(probe.status, 0, probe.stderr);
  assert.deepEqual(JSON.parse(probe.stdout), []);

  const windowsLike = hardenedChildEnvironment({
    Path: "C:\\Windows\\System32",
    SystemRoot: "C:\\Windows",
    USERPROFILE: "C:\\Users\\safe",
    PATHEXT: ".COM;.EXE;.BAT;.CMD",
    APPDATA: "C:\\Users\\safe\\AppData\\Roaming",
    LOCALAPPDATA: "C:\\Users\\safe\\AppData\\Local",
    npm_execpath: "C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js",
  });
  assert.equal(windowsLike.PATH, "C:\\Windows\\System32");
  assert.equal(windowsLike.USERPROFILE, "C:\\Users\\safe");
  for (const key of ["APPDATA", "LOCALAPPDATA", "npm_execpath"]) assert.equal(key in windowsLike, false);
});

test("locked installs reject unreviewed dependency lifecycle scripts", async () => {
  const lockfile = JSON.parse(await readFile(new URL("../package-lock.json", import.meta.url), "utf8"));
  assert.doesNotThrow(() => assertReviewedInstallScripts(lockfile));
  const unexpected = structuredClone(lockfile);
  unexpected.packages["node_modules/unreviewed"] = { version: "1.0.0", hasInstallScript: true };
  assert.throws(() => assertReviewedInstallScripts(unexpected), /unreviewed dependency lifecycle scripts/);
  const changed = structuredClone(lockfile);
  const [reviewedPath] = REVIEWED_IGNORED_LIFECYCLE_SCRIPTS.keys();
  changed.packages[reviewedPath].version = "999.0.0";
  assert.throws(() => assertReviewedInstallScripts(changed), /reviewed ignored lifecycle script changed/);
});

test("the adapter emits one bounded non-searchable current-source stub without ancestor content", async () => {
  const root = await portalFixture();
  try {
    const source = path.join(root, "docs/guide.md");
    await writeFile(source, "---\nid: TSK-101\ntitle: Guide\ndepends_on: [TSK-102]\n---\n\n# Guide\n\nGrounded content references TSK-102.\n");
    await writeFile(path.join(root, "docs/target.md"), "---\nid: TSK-102\ntitle: Current target\ndepends_on: [TSK-101]\n---\n\n# Target\n\nThis current page references TSK-101.\n");
    commitFixture(root, "add valid guide");
    runAdapter(root);
    const prior = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
    assert.match(prior, /Grounded content/);
    await writeFile(source, "---\nid: TSK-101\ntitle: [broken\n");
    commitFixture(root, "break guide");
    runAdapter(root);
    const output = path.join(root, "src/content/docs/reference/guide.md");
    const first = await readFile(output, "utf8");
    assert.equal(first.match(/Source unavailable:/g)?.length, 1);
    assert.doesNotMatch(first, /Grounded content|Current target/);
    runAdapter(root);
    const second = await readFile(output, "utf8");
    assert.equal(second, first);
    const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    const stale = evidence.pages.find((page) => page.source_path === "docs/guide.md");
    const target = evidence.pages.find((page) => page.source_path === "docs/target.md");
    assert.equal(stale.stale, true);
    assert.equal(stale.searchable, false);
    assert.deepEqual(stale.snippets, []);
    assert.deepEqual(stale.ids, []);
    assert.deepEqual(stale.unavailable_ids, ["TSK-101"]);
    assert.deepEqual(stale.relationships, []);
    assert.equal(typeof stale.stale_reason, "string");
    assert.equal("last_good_commit" in stale, false);
    assert.equal("last_good_source_sha256" in stale, false);
    assert.deepEqual(target.backlinks, []);
    const targetOutput = await readFile(path.join(root, "src/content/docs/reference/target.md"), "utf8");
    assert.match(targetOutput, /TSK-101 \(stale\)/);
    assert.doesNotMatch(targetOutput, /### Inverse links/);
    const landing = await readFile(path.join(root, "src/content/docs/reference/index.md"), "utf8");
    assert.doesNotMatch(landing, /Guide/);
    const llms = await readFile(path.join(root, "public/llms.txt"), "utf8");
    assert.doesNotMatch(llms, /reference\/guide/);
  } finally { await rm(root, treeRemoval); }
});

test("the adapter refuses config and output symlinks without changing their targets", { skip: process.platform === "win32" }, async () => {
  const { symlink } = await import("node:fs/promises");
  const configRoot = await portalFixture();
  const outputRoot = await portalFixture();
  try {
    const outsideConfig = path.join(configRoot, "outside-config.json");
    const config = await readFile(path.join(configRoot, "portal.config.json"));
    await writeFile(outsideConfig, config);
    await rm(path.join(configRoot, "portal.config.json"));
    await symlink(outsideConfig, path.join(configRoot, "portal.config.json"));
    assert.match(runAdapter(configRoot, false).stderr, /symlink refused|must match HEAD exactly/);

    await writeFile(path.join(outputRoot, "docs/guide.md"), "# Guide\n");
    commitFixture(outputRoot, "add output fixture source");
    const sentinel = path.join(outputRoot, "sentinel.txt");
    await writeFile(sentinel, "safe");
    await mkdir(path.join(outputRoot, "public"));
    await symlink(sentinel, path.join(outputRoot, "public/llms.txt"));
    assert.match(runAdapter(outputRoot, false).stderr, /symlink refused/);
    assert.equal(await readFile(sentinel, "utf8"), "safe");
  } finally {
    await rm(configRoot, treeRemoval);
    await rm(outputRoot, treeRemoval);
  }
});

test("the adapter rejects reserved routes and stubs non-UTF-8 source bytes", async () => {
  const reservedRoot = await portalFixture();
  const encodingRoot = await portalFixture();
  try {
    await writeFile(path.join(reservedRoot, "docs/index.md"), "# Reserved\n");
    commitFixture(reservedRoot, "reserved source");
    assert.match(runAdapter(reservedRoot, false).stderr, /reserved generated route/);
    await writeFile(path.join(encodingRoot, "docs/binary.md"), Buffer.from([0xff, 0xfe, 0xfd]));
    commitFixture(encodingRoot, "binary source");
    runAdapter(encodingRoot);
    const stub = await readFile(path.join(encodingRoot, "src/content/docs/reference/binary.md"), "utf8");
    assert.match(stub, /Source unavailable:/);
    assert.doesNotMatch(stub, /data-pagefind-body|data-codeflow-search-root/);
  } finally {
    await rm(reservedRoot, treeRemoval);
    await rm(encodingRoot, treeRemoval);
  }
});

test("the adapter refuses dirty snapshot states and dangerous source links", async () => {
  for (const state of ["modified", "staged", "untracked", "deleted"]) {
    const root = await portalFixture();
    try {
      const source = path.join(root, "docs/guide.md");
      await writeFile(source, "# Guide\n");
      commitFixture(root, "add guide");
      if (state === "modified") await writeFile(source, "# Modified\n");
      if (state === "staged") { await writeFile(source, "# Staged\n"); git(root, ["add", "docs/guide.md"]); }
      if (state === "untracked") await writeFile(path.join(root, "docs/new.md"), "# New\n");
      if (state === "deleted") await rm(source);
      assert.match(runAdapter(root, false).stderr, /must match HEAD exactly/);
    } finally { await rm(root, treeRemoval); }
  }
  const unsafe = await portalFixture();
  try {
    await writeFile(path.join(unsafe, "docs/guide.md"), "# Guide\n\n[unsafe](javascript:alert(1))\n");
    commitFixture(unsafe, "unsafe link");
    assert.match(runAdapter(unsafe, false).stderr, /unsafe Markdown URL scheme/);
  } finally { await rm(unsafe, treeRemoval); }
});

test("HEAD cleanliness exempts ignored untracked litter and nothing else", async () => {
  const tracked = await portalFixture();
  try {
    await writeFile(path.join(tracked, ".gitignore"), "*.log\n");
    await writeFile(path.join(tracked, "docs/guide.md"), "# Guide\n");
    await writeFile(path.join(tracked, "docs/audit.log"), "committed\n");
    git(tracked, ["add", "-f", "docs/audit.log"]);
    commitFixture(tracked, "commit a file an ignore pattern also matches");
    await writeFile(path.join(tracked, "docs/audit.log"), "edited after HEAD\n");
    assert.match(runAdapter(tracked, false).stderr, /must match HEAD exactly: docs\/audit\.log/);
  } finally { await rm(tracked, treeRemoval); }

  const litter = await portalFixture();
  try {
    await writeFile(path.join(litter, ".gitignore"), "__pycache__/\n**/.claude/.cc-writes/\n");
    await writeFile(path.join(litter, "docs/guide.md"), "# Guide\n");
    commitFixture(litter, "commit a source root beside ignore patterns");
    await mkdir(path.join(litter, "docs/__pycache__"), { recursive: true });
    await mkdir(path.join(litter, "docs/.claude/.cc-writes"), { recursive: true });
    await writeFile(path.join(litter, "docs/__pycache__/tool.cpython-313.pyc"), "harness litter\n");
    await writeFile(path.join(litter, "docs/.claude/.cc-writes/journal.jsonl"), "{}\n");
    runAdapter(litter);
    const evidence = JSON.parse(await readFile(path.join(litter, ".portal/generated/evidence.json"), "utf8"));
    assert.deepEqual(evidence.pages.map((page) => page.source_path), ["docs/guide.md"]);
  } finally { await rm(litter, treeRemoval); }

  const untracked = await portalFixture();
  try {
    await writeFile(path.join(untracked, ".gitignore"), "__pycache__/\n");
    await writeFile(path.join(untracked, "docs/guide.md"), "# Guide\n");
    commitFixture(untracked, "commit a source root before adding a new source");
    await writeFile(path.join(untracked, "docs/draft.md"), "# Draft\n");
    assert.match(runAdapter(untracked, false).stderr, /must match HEAD exactly: docs\/draft\.md/);
  } finally { await rm(untracked, treeRemoval); }

  const repositoryExcluded = await portalFixture();
  try {
    await writeFile(path.join(repositoryExcluded, "docs/guide.md"), "# Guide\n");
    commitFixture(repositoryExcluded, "commit a source root before a repository exclude file matches a new source");
    await writeFile(path.join(repositoryExcluded, ".git/info/exclude"), "docs/draft.md\n");
    await writeFile(path.join(repositoryExcluded, "docs/draft.md"), "# Draft\n");
    assert.match(git(repositoryExcluded, ["status", "--porcelain=v1", "--ignored=matching", "--", "docs"]), /^!! docs\/draft\.md$/m);
    assert.match(runAdapter(repositoryExcluded, false).stderr, /must match HEAD exactly: docs\/draft\.md/);
  } finally { await rm(repositoryExcluded, treeRemoval); }

  const userIgnored = await portalFixture();
  try {
    await writeFile(path.join(userIgnored, "docs/guide.md"), "# Guide\n");
    commitFixture(userIgnored, "commit a source root before a per-user ignore file matches a new source");
    const excludes = path.join(userIgnored, "user-ignore");
    await writeFile(excludes, "docs/draft.md\n");
    git(userIgnored, ["config", "core.excludesFile", excludes]);
    await writeFile(path.join(userIgnored, "docs/draft.md"), "# Draft\n");
    assert.match(git(userIgnored, ["status", "--porcelain=v1", "--ignored=matching", "--", "docs"]), /^!! docs\/draft\.md$/m);
    assert.match(runAdapter(userIgnored, false).stderr, /must match HEAD exactly: docs\/draft\.md/);
  } finally { await rm(userIgnored, treeRemoval); }
});

test("masked source, token, and media edits block publication", async () => {
  for (const flag of ["--assume-unchanged", "--skip-worktree"]) {
    const root = await portalFixture();
    try {
      const source = path.join(root, "docs/guide.md");
      await writeFile(source, "# Committed guide\n\nCommitted truth.\n");
      commitFixture(root, "add committed guide");
      git(root, ["update-index", flag, "docs/guide.md"]);
      await writeFile(source, "# Hidden worktree edit\n\nMust not be published.\n");
      assert.match(runAdapter(root, false).stderr, /portal source does not match/);
    } finally { await rm(root, treeRemoval); }
  }

  const runtime = await portalFixture();
  try {
    await writeFile(path.join(runtime, "docs/guide.md"), "# Guide\n");
    commitFixture(runtime, "add runtime fixture source");
    git(runtime, ["update-index", "--assume-unchanged", "portal.config.json"]);
    const config = JSON.parse(await readFile(path.join(runtime, "portal.config.json"), "utf8"));
    config.title = "Hidden runtime mutation";
    await writeFile(path.join(runtime, "portal.config.json"), `${JSON.stringify(config)}\n`);
    assert.match(runAdapter(runtime, false).stderr, /runtime input does not match/);
  } finally { await rm(runtime, treeRemoval); }

  for (const input of ["primitive token import", "referenced media"]) {
    const root = await portalFixture();
    try {
      const configPath = path.join(root, "portal.config.json");
      const config = JSON.parse(await readFile(configPath, "utf8"));
      await writeFile(path.join(root, "docs/guide.md"), input === "referenced media" ? "# Guide\n\n![Diagram](../assets/diagram.png)\n" : "# Guide\n");
      let inputPath;
      if (input === "primitive token import") {
        inputPath = "tokens.json";
        config.primitive_tokens = inputPath;
        await writeFile(path.join(root, inputPath), JSON.stringify({ schema_version: 1, light: { accent: "#005f56" }, dark: { accent: "#72e2cf" } }));
      } else {
        inputPath = "assets/diagram.png";
        await mkdir(path.join(root, "assets"));
        await writeFile(path.join(root, inputPath), pngHeader(1, 1));
      }
      await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
      commitFixture(root, `add ${input}`);
      git(root, ["update-index", "--assume-unchanged", inputPath]);
      if (input === "primitive token import") await writeFile(path.join(root, inputPath), JSON.stringify({ schema_version: 1, light: { accent: "#006f66" }, dark: { accent: "#82f2df" } }));
      else await writeFile(path.join(root, inputPath), pngHeader(2, 1));
      assert.match(runAdapter(root, false).stderr, new RegExp(`${input} does not match`));
    } finally { await rm(root, treeRemoval); }
  }
});

test("tracked public runtime bytes are authoritative and untracked active content is refused", async () => {
  for (const flag of ["--assume-unchanged", "--skip-worktree"]) {
    const root = await selfContainedPortalFixture();
    try {
      const favicon = path.join(root, "public/favicon.svg");
      git(root, ["update-index", flag, "public/favicon.svg"]);
      await writeFile(favicon, "<svg><script>masked()</script></svg>");
      assert.match(runLocalAdapter(root, false).stderr, /portal runtime input does not match/);
    } finally { await rm(root, treeRemoval); }
  }
  const root = await selfContainedPortalFixture();
  try {
    const nodeVersionPath = path.join(root, ".node-version");
    const nodeVersion = await readFile(nodeVersionPath, "utf8");
    await writeFile(nodeVersionPath, nodeVersion.replace(/\r?\n/g, "\r\n"));
    await writeFile(path.join(root, "public/rogue.html"), "<script>rogue()</script>");
    assert.match(runLocalAdapter(root, false).stderr, /must match HEAD exactly|refusing uncommitted portal file/);
  } finally { await rm(root, treeRemoval); }
});

test("Git status pathspecs are split below Windows process limits", () => {
  const pathspecs = Array.from({ length: 1_000 }, (_, index) => `:(top,literal)assets/media/${String(index).padStart(4, "0")}/${"x".repeat(80)}.png`);
  const batches = boundedPathspecBatches(pathspecs);
  assert.ok(batches.length > 1);
  assert.equal(batches.flat().length, pathspecs.length);
  for (const batch of batches) {
    assert.ok(batch.length <= 64);
    assert.ok(batch.reduce((units, item) => units + item.length + 1, 0) <= 8 * 1024);
  }
});

test("a source-root pathspec does not capture a similarly prefixed ignored directory", async () => {
  const root = await portalFixture();
  try {
    await writeFile(path.join(root, "docs/guide.md"), "# Guide\n");
    await writeFile(path.join(root, ".gitignore"), "docs-cache/\n");
    commitFixture(root, "add literal source root");
    await mkdir(path.join(root, "docs-cache"));
    await writeFile(path.join(root, "docs-cache/generated.md"), "# Not a source\n");
    runAdapter(root);
    const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    assert.deepEqual(evidence.pages.map((page) => page.source_path), ["docs/guide.md"]);
  } finally { await rm(root, treeRemoval); }
});

test("source roots are committed directories with publishable Markdown", async () => {
  for (const scenario of ["file", "no-markdown"]) {
    const root = await portalFixture();
    try {
      const configPath = path.join(root, "portal.config.json");
      const config = JSON.parse(await readFile(configPath, "utf8"));
      if (scenario === "file") {
        await writeFile(path.join(root, "README.md"), "# Root file\n");
        config.source_roots = ["README.md"];
      } else {
        await writeFile(path.join(root, "docs/notes.txt"), "not Markdown\n");
      }
      await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
      commitFixture(root, `source root ${scenario}`);
      assert.match(runAdapter(root, false).stderr, scenario === "file" ? /committed directory, not a file/ : /no publishable Markdown/);
    } finally { await rm(root, treeRemoval); }
  }
});

test("monorepo source roots produce one deterministic global-to-area route graph", async () => {
  const root = await portalFixture();
  try {
    await mkdir(path.join(root, "apps/web/docs"), { recursive: true });
    await mkdir(path.join(root, "services/api/docs"), { recursive: true });
    await writeFile(path.join(root, "docs/product.md"), "# Product\n");
    await writeFile(path.join(root, "apps/web/docs/journey.md"), "# Web journey\n");
    await writeFile(path.join(root, "services/api/docs/contract.md"), "# API contract\n");
    const configPath = path.join(root, "portal.config.json");
    const config = JSON.parse(await readFile(configPath, "utf8"));
    config.source_roots = ["docs", "apps", "apps/web/docs", "services/api/docs"];
    config.layers = [
      { id: "orient", label: "Orient", description: "Global", paths: ["docs/product.md"] },
      { id: "web", label: "Web", description: "Web surface", prefixes: ["apps/web/docs"] },
      { id: "api", label: "API", description: "API area", prefixes: ["services/api/docs"] },
      { id: "reference", label: "Reference", description: "Reference", fallback: true },
    ];
    await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
    commitFixture(root, "monorepo route fixture");
    runAdapter(root);
    const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    assert.deepEqual(evidence.pages.map(({ source_path, route }) => [source_path, route]), [
      ["apps/web/docs/journey.md", "web/journey"],
      ["docs/product.md", "orient/product"],
      ["services/api/docs/contract.md", "api/contract"],
    ]);

    await mkdir(path.join(root, "packages/web"), { recursive: true });
    await rename(path.join(root, "apps/web/docs"), path.join(root, "packages/web/handbook"));
    config.source_roots = ["docs", "packages/web/handbook", "services/api/docs"];
    config.layers[1].prefixes = ["packages/web/handbook"];
    await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
    commitFixture(root, "move web documentation root");
    runAdapter(root);
    const moved = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    assert.equal(moved.pages.find((page) => page.source_path.endsWith("journey.md")).route, "web/journey");
  } finally { await rm(root, treeRemoval); }
});

test("different source roots cannot claim the same semantic route", async () => {
  const root = await portalFixture();
  try {
    await mkdir(path.join(root, "archive"));
    await writeFile(path.join(root, "docs/guide.md"), "# Current guide\n");
    await writeFile(path.join(root, "archive/guide.md"), "# Archived guide\n");
    const configPath = path.join(root, "portal.config.json");
    const config = JSON.parse(await readFile(configPath, "utf8"));
    config.source_roots = ["docs", "archive"];
    await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
    commitFixture(root, "route collision fixture");
    assert.match(runAdapter(root, false).stderr, /route collision/);
  } finally { await rm(root, treeRemoval); }
});

test("generated strict-ID previews are source-grounded and keyboard-native", async () => {
  const root = await portalFixture();
  try {
    await mkdir(path.join(root, "docs/decisions"), { recursive: true });
    await writeFile(path.join(root, "docs/guide.md"), "# Guide\n\nSee ADR-0001.\n");
    await writeFile(path.join(root, "docs/decisions/ADR-0001.md"), "---\nid: ADR-0001\ntitle: Keep source truth\nstatus: accepted\n---\n\n# Decision\n");
    commitFixture(root, "add linked records");
    runAdapter(root);
    const landing = await readFile(path.join(root, "src/content/docs/reference/index.md"), "utf8");
    assert.match(landing, /^title: "Reference"$/m);
    assert.doesNotMatch(landing, /^# Reference$/m);
    const rendered = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
    // An explanatory page names its class on its search root.
    assert.match(rendered, /<div data-pagefind-body data-codeflow-search-root="reference\/guide" data-cf-page-class="explanatory">/);
    assert.match(rendered, /<span class="portal-id-preview"><a href="\/system\/decisions\/ADR-0001\/" aria-describedby="portal-preview-[^"]+">ADR-0001<\/a>/);
    assert.match(rendered, /role="tooltip"><strong>Keep source truth<\/strong><span>Status: accepted<\/span><span>Source: <code>docs\/decisions\/ADR-0001.md<\/code><\/span>/);
  } finally { await rm(root, treeRemoval); }
});

test("pinned source links use known provider routes and fall back visibly", async () => {
  for (const [repositoryUrl, expectedFile, expectedDirectory, directoryTerminator = ""] of [
    ["https://github.com/example/repository", "/blob/", "/tree/"],
    ["https://gitlab.com/example/repository", "/-/blob/", "/-/tree/"],
    ["https://bitbucket.org/example/repository", "/src/", "/src/", "\\/"],
    ["https://source.example/repository", null, null],
  ]) {
    const root = await portalFixture();
    try {
      const configPath = path.join(root, "portal.config.json");
      const config = JSON.parse(await readFile(configPath, "utf8"));
      config.repository_url = repositoryUrl;
      config.exclude = ["docs/excluded.md"];
      await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
      await writeFile(path.join(root, "docs/excluded.md"), "# Excluded but committed\n");
      await mkdir(path.join(root, "docs/Mixed Case + café"), { recursive: true });
      await writeFile(path.join(root, "docs/Mixed Case + café/fixture.txt"), "committed directory member\n");
      await writeFile(path.join(root, "docs/guide (one).md"), "# Guide\n\n[Excluded source](excluded.md)\n\n[Excluded reference][excluded]\n\n[Directory](<Mixed Case + café/?plain=1#readme>)\n\n[Directory reference][directory]\n\n[excluded]: excluded.md\n[directory]: <Mixed Case + café>\n");
      commitFixture(root, "configure source provider");
      const commit = git(root, ["rev-parse", "HEAD"]).trim();
      runAdapter(root);
      const output = await readFile(path.join(root, "src/content/docs/reference/guide (one).md"), "utf8");
      assert.match(output, /<code>docs\/guide \(one\)\.md<\/code> at <code>[a-f0-9]{12}<\/code>/);
      if (expectedFile === null) {
        assert.doesNotMatch(output, /<a[^>]+>Excluded source<\/a>/);
        assert.match(output, /Excluded source \(<code>docs\/excluded\.md<\/code> at <code>[a-f0-9]{12}<\/code>\)/);
        assert.match(output, /Excluded reference \(<code>docs\/excluded\.md<\/code> at <code>[a-f0-9]{12}<\/code>\)/);
        assert.doesNotMatch(output, /<a[^>]+>Directory<\/a>/);
        assert.match(output, /Directory \(<code>docs\/Mixed Case \+ café<\/code> at <code>[a-f0-9]{12}<\/code>\)/);
        assert.match(output, /Directory reference \(<code>docs\/Mixed Case \+ café<\/code> at <code>[a-f0-9]{12}<\/code>\)/);
      } else {
        assert.match(output, new RegExp(`${expectedFile.replaceAll("/", "\\/")}${commit}\\/docs\\/guide%20%28one%29\\.md`));
        assert.match(output, new RegExp(`${expectedFile.replaceAll("/", "\\/")}${commit}\\/docs\\/excluded\\.md`));
        assert.match(output, new RegExp(`${expectedDirectory.replaceAll("/", "\\/")}${commit}\\/docs\\/Mixed%20Case%20%2B%20caf%C3%A9${directoryTerminator}\\?plain=1#readme`));
        assert.match(output, new RegExp(`${expectedDirectory.replaceAll("/", "\\/")}${commit}\\/docs\\/Mixed%20Case%20%2B%20caf%C3%A9`));
        assert.match(output, /Excluded reference/);
      }
    } finally { await rm(root, treeRemoval); }
  }
});

test("source and configuration metadata cannot inject active generated Markdown", async () => {
  const root = await portalFixture();
  try {
    const configPath = path.join(root, "portal.config.json");
    const config = JSON.parse(await readFile(configPath, "utf8"));
    config.layers[2].label = "Reference <script>globalThis.pwned=1</script>";
    config.layers[2].description = "![probe](https://attacker.invalid/layer.png)";
    await writeFile(configPath, `${JSON.stringify(config, null, 2)}\n`);
    await writeFile(path.join(root, "docs/guide.md"), `---\nid: TSK-0101\ntitle: ${JSON.stringify("Guide <script>globalThis.pwned=2</script>")}\nstatus: ${JSON.stringify("![probe](https://attacker.invalid/status.png)")}\n---\n\n# Safe body\n`);
    commitFixture(root, "add hostile metadata");
    runAdapter(root);
    const landing = await readFile(path.join(root, "src/content/docs/reference/index.md"), "utf8");
    const landingBody = landing.slice(landing.indexOf("---", 4) + 3);
    assert.doesNotMatch(landingBody, /<script>|!\[probe\]\(https:/);
    assert.match(landingBody, /&lt;script&gt;/);
    assert.equal(landingBody.includes("https&#58;//attacker\\.invalid"), true);
    const page = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
    const body = page.slice(page.indexOf("---", 4) + 3);
    assert.doesNotMatch(body, /<script>|!\[probe\]\(https:/);
    assert.equal(body.includes("https&#58;//attacker\\.invalid"), true);

    await writeFile(path.join(root, "docs/guide.md"), "---\ntitle: [![probe](https://attacker.invalid/stale.png)\n---\n\n# Broken\n");
    commitFixture(root, "break hostile source");
    runAdapter(root);
    const stale = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
    const staleBody = stale.slice(stale.indexOf("---", 4) + 3);
    assert.doesNotMatch(staleBody, /<script>|!\[probe\]\(https:|data-pagefind-body|data-codeflow-search-root/);
    assert.match(staleBody, /Source unavailable:/);
  } finally { await rm(root, treeRemoval); }
});

test("stale output never republishes authenticated ancestors or forged prior generated bytes", async () => {
  const root = await portalFixture();
  try {
    const source = path.join(root, "docs/guide.md");
    await writeFile(source, "---\nid: TSK-0102\ntitle: Authenticated guide\n---\n\n# Safe ancestor\n\nGrounded content.\n");
    commitFixture(root, "add valid ancestor");
    runAdapter(root);
    const output = path.join(root, "src/content/docs/reference/guide.md");
    await writeFile(output, "<script>globalThis.pwned=1</script><img src=https://attacker.invalid/pixel.png>");
    const evidencePath = path.join(root, ".portal/generated/evidence.json");
    const forged = JSON.parse(await readFile(evidencePath, "utf8"));
    forged.pages[0].built_from_commit = "f".repeat(40);
    forged.pages[0].source_sha256 = sha256("forged");
    forged.pages[0].output_markdown_sha256 = sha256(await readFile(output));
    await writeFile(evidencePath, JSON.stringify(forged));

    await writeFile(source, "---\ntitle: [broken\n---\n");
    commitFixture(root, "break current source");
    runAdapter(root);
    const stale = await readFile(output, "utf8");
    assert.match(stale, /Source unavailable:/);
    assert.match(stale, /the previous version of this page is not shown/);
    assert.doesNotMatch(stale, /# Safe ancestor|Grounded content|globalThis\.pwned|<img|attacker\.invalid|built_from_commit=f{40}|codeflow-last-good-provenance/);
  } finally { await rm(root, treeRemoval); }
});

test("the AST adapter rewrites cross-layer documents and copies bounded committed media", async () => {
  const root = await portalFixture();
  try {
    await mkdir(path.join(root, "docs/decisions"), { recursive: true });
    await mkdir(path.join(root, "docs/media"), { recursive: true });
    await writeFile(path.join(root, "docs/decisions/ADR-0001.md"), "---\nid: ADR-0001\ntitle: Decision\n---\n\n# Decision\n\n## Outcome\n");
    const png = pngHeader(1, 1);
    await writeFile(path.join(root, "docs/media/flow.png"), png);
    await writeFile(path.join(root, "docs/guide.md"), "# Guide\n\n[Decision](decisions/ADR-0001.md#outcome)\n\n![Flow](media/flow.png)\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\n`[literal](missing.md)`\n");
    commitFixture(root, "add AST fixture");
    runAdapter(root);
    const rendered = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
    assert.match(rendered, /\[Decision\]\(\/system\/decisions\/ADR-0001\/#outcome\)/);
    const mediaRoute = `media/${sha256("docs/media/flow.png").slice(0, 16)}-flow.png`;
    assert.match(rendered, new RegExp(`!\\[Flow\\]\\(\\/${mediaRoute.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\)`));
    assert.deepEqual(await readFile(path.join(root, "public", mediaRoute)), png);
    assert.match(rendered, /\| A \| B \|/);
    assert.match(rendered, /`\[literal\]\(missing\.md\)`/);
  } finally { await rm(root, treeRemoval); }
});

test("the adapter rejects raster truncation, type mismatch, and dimension bombs", async () => {
  for (const [name, bytes, expected] of [
    ["truncated.png", Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), /truncated or invalid/],
    ["mismatch.jpg", pngHeader(1, 1), /do not match the approved raster type/],
    ["bomb.png", pngHeader(8192, 8192), /dimensions exceed the portal limit/],
  ]) {
    const root = await portalFixture();
    try {
      await mkdir(path.join(root, "docs/media"));
      await writeFile(path.join(root, `docs/media/${name}`), bytes);
      await writeFile(path.join(root, "docs/guide.md"), `# Guide\n\n![Fixture](media/${name})\n`);
      commitFixture(root, `add ${name}`);
      assert.match(runAdapter(root, false).stderr, expected);
    } finally { await rm(root, treeRemoval); }
  }
});

test("the AST adapter fails broken documents and repository traversal", async () => {
  for (const link of ["missing.md", "../../outside.png", "#missing-heading"]) {
    const root = await portalFixture();
    try {
      await writeFile(path.join(root, "docs/guide.md"), `# Guide\n\n[Broken](${link})\n`);
      commitFixture(root, "add broken link");
      assert.match(runAdapter(root, false).stderr, /does not exist|stay beneath|fragment/);
    } finally { await rm(root, treeRemoval); }
  }
});

test("the home page renders the configured layers as one reading path figure", async () => {
  const root = await portalFixture();
  try {
    await configureFixture(root, {
      layers: [
        { id: "orient", label: "Orient", description: "Purpose and capabilities.", paths: ["docs/product.md"] },
        { id: "system", label: "System", description: "Architecture in effect.", prefixes: ["docs/architecture"] },
        { id: "operate", label: "Operate", description: "Running the system.", prefixes: ["docs/operate"] },
        { id: "reference", label: "Reference", description: "Lookups and evidence.", fallback: true },
      ],
    });
    await writeFile(path.join(root, "docs/product.md"), "# Product\n\nWhat it is.\n");
    commitFixture(root, "configure four layers");
    runAdapter(root);
    const index = await readFile(path.join(root, "src/content/docs/index.md"), "utf8");
    assert.deepEqual([...index.matchAll(/<span class="k">([^<]+)<\/span>/g)].map((match) => match[1]), ["Orient", "System", "Operate", "Reference"]);
    assert.deepEqual([...index.matchAll(/<span class="s">([^<]+)<\/span>/g)].map((match) => match[1]), ["Purpose and capabilities.", "Architecture in effect.", "Running the system.", "Lookups and evidence."]);
    assert.match(index, /This guide reads in 4 steps, from Orient to Reference/);
    assert.match(index, /Start with \[Orient\]\(\/orient\/\)/);
    // The landing has no sidebar, so its reading path is its navigation
    // landmark and carries the name a screen reader announces.
    assert.match(index, /<nav class="portal-reading-path-nav" aria-label="Reading path"><figure class="portal-stage portal-reading-path">/);
    assert.equal(index.includes("portal-journey"), false);
  } finally { await rm(root, treeRemoval); }
});

test("a layer landing lists its pages in configured reading order", async () => {
  const root = await portalFixture();
  try {
    await configureFixture(root, {
      layers: [
        { id: "orient", label: "Orient", description: "Purpose first.", paths: ["docs/zulu.md", "docs/alpha.md"], prefixes: ["docs/notes", "docs/zulu"] },
        { id: "system", label: "System", description: "System", prefixes: ["docs/architecture"] },
        { id: "reference", label: "Reference", description: "Reference", fallback: true },
      ],
    });
    await writeFile(path.join(root, "docs/zulu.md"), "# Zulu\n\nConfigured first.\n");
    await writeFile(path.join(root, "docs/alpha.md"), "# Alpha\n\nConfigured second.\n");
    await mkdir(path.join(root, "docs/notes"));
    await mkdir(path.join(root, "docs/zulu"));
    await writeFile(path.join(root, "docs/notes/swept.md"), "# Swept\n\nMatched by prefix.\n");
    await writeFile(path.join(root, "docs/zulu/deep.md"), "# Deep\n\nNested beneath Zulu.\n");
    commitFixture(root, "add configured, nested and swept sources");
    runAdapter(root);
    const landing = await readFile(path.join(root, "src/content/docs/orient/index.md"), "utf8");
    assert.deepEqual([...landing.matchAll(/<span class="t">([^<]+)<\/span>/g)].map((match) => match[1]), ["Zulu", "Deep", "Alpha", "Swept"]);
    assert.match(landing, /Purpose first\./);
    assert.match(landing, /Start with \[Zulu\]\(\/orient\/zulu\/\); the sidebar follows the same order/);
    assert.equal(/^- \[/m.test(landing), false);
    const order = async (file) => Number((await readFile(path.join(root, "src/content/docs", file), "utf8")).match(/^sidebar:\n  order: (\d+)$/m)[1]);
    assert.deepEqual(await Promise.all(["orient/index.md", "orient/zulu.md", "orient/zulu/deep.md", "orient/alpha.md", "orient/notes/swept.md"].map(order)), [0, 1, 2, 3, 4]);
  } finally { await rm(root, treeRemoval); }
});

test("capability fences render as generated tables and never as raw YAML", async () => {
  const root = await portalFixture();
  try {
    await writeFile(path.join(root, "docs/capabilities.md"), [
      "# Capabilities",
      "",
      "| Capability | Name | Area | Status | Epics | Purpose |",
      "|---|---|---|---|---|---|",
      "| CAP-001 | first | engine | shipped | none | hand written |",
      "",
      "## CAP-001: first",
      "",
      "```yaml",
      "id: CAP-001",
      "name: first",
      "area: engine",
      "status: shipped",
      "verified_by: [\"cargo test one\"]",
      "```",
      "",
      "The first capability.",
      "",
      "## CAP-002: second",
      "",
      "```yaml",
      "id: CAP-002",
      "name: second",
      "area: scaffold",
      "status: building",
      "```",
      "",
      "The second capability.",
      "",
    ].join("\n"));
    commitFixture(root, "add a capability registry");
    runAdapter(root);
    const page = (await readFile(path.join(root, "src/content/docs/reference/capabilities.md"), "utf8")).replace(/[ \t]+/g, " ").replace(/-+ \|/g, "--- |");
    assert.match(page, /\| Capability \| Name \| Area \| Status \|/);
    assert.match(page, /\| CAP-001 \| first \| engine \| shipped \|/);
    assert.match(page, /\| CAP-002 \| second \| scaffold \| building \|/);
    assert.equal(page.includes("hand written"), false);
    assert.equal(page.includes("```yaml"), false);
    assert.equal(page.match(/portal-definition/g).length, 2);
    assert.match(page, /\| verified\\_by \| cargo test one \|/);
    assert.match(page, /^## CAP-001: first$/m);
  } finally { await rm(root, treeRemoval); }
});

test("the records switch drops record sources and points at their folders", async () => {
  const root = await portalFixture();
  try {
    await configureFixture(root, {
      repository_url: "https://github.com/example/repo",
      layers: [
        { id: "orient", label: "Orient", description: "Orientation", paths: ["docs/product.md"] },
        { id: "system", label: "System", description: "System", prefixes: ["docs/architecture"] },
        { id: "reference", label: "Reference", description: "Reference", fallback: true },
      ],
      records: {
        enabled: false,
        layer: "system",
        pointers: [
          { folder: "docs/decisions", id_prefix: "ADR", purpose: "Accepted decisions." },
          { folder: "project-management/epics", id_prefix: "EPC", purpose: "Bodies of work." },
          { folder: "project-management/tasks", id_prefix: "TSK", purpose: "Units of work." },
          { folder: "project-management/specs", id_prefix: "SPC", purpose: "Planning inputs." },
        ],
      },
    });
    await mkdir(path.join(root, "docs/decisions"), { recursive: true });
    await mkdir(path.join(root, "project-management/epics"), { recursive: true });
    await mkdir(path.join(root, "project-management/tasks"), { recursive: true });
    await writeFile(path.join(root, "docs/product.md"), "# Product\n\nCites ADR-0001 in prose.\n");
    await writeFile(path.join(root, "docs/decisions/ADR-0001-first-choice.md"), "---\nid: ADR-0001\n---\n\n# First choice\n\nBody.\n");
    await writeFile(path.join(root, "docs/decisions/README.md"), "# Decisions\n\nIndex.\n");
    await writeFile(path.join(root, "project-management/epics/EPC-001.md"), "---\nid: EPC-001\n---\n\n# Epic\n");
    await writeFile(path.join(root, "project-management/tasks/TSK-001.md"), "---\nid: TSK-001\n---\n\n# Task\n");
    commitFixture(root, "add record folders beside the guide");
    runAdapter(root);
    const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    assert.equal(evidence.pages.some((page) => page.source_path.startsWith("docs/decisions/")), false);
    assert.equal(evidence.pages.some((page) => page.route.startsWith("records/")), false);
    const llms = await readFile(path.join(root, "public/llms.txt"), "utf8");
    assert.equal(llms.includes("ADR-0001"), false);
    const pointer = await readFile(path.join(root, "src/content/docs/system/records.md"), "utf8");
    assert.match(pointer, /title: "Where decisions and work records live"/);
    assert.equal(pointer.match(/^\| `/gm).length, 4);
    assert.match(pointer, /<div class="portal-record-folders">\n\n\| Folder \| Purpose \| Count \| Repository \|\n[\s\S]*\|\n\n<\/div>\n/);
    assert.match(pointer, new RegExp("\\| `docs/decisions` \\| Accepted decisions\\\\\\. \\| 1 \\| \\[docs/decisions\\]\\(https://github\\.com/example/repo/tree/[0-9a-f]{40}/docs/decisions\\) \\|"));
    assert.match(pointer, /\| `project-management\/specs` \| Planning inputs\\\. \| none yet \| `project-management\/specs` \|/);
    assert.match(pointer, /3 of them sit in 4 repository folders/);
    assert.match(pointer, /ADR, EPC, TSK, SPC/);
    const landing = await readFile(path.join(root, "src/content/docs/system/index.md"), "utf8");
    assert.match(landing, /<span class="t">Where decisions and work records live<\/span><\/a><\/li><\/ol>/);
  } finally { await rm(root, treeRemoval); }
});

test("the starter default points at decisions instead of publishing them", async () => {
  // The same shape as assets/docs-portal/starter/portal.config.json, which the
  // manifest consistency test pins; this proves what that shape publishes.
  const root = await portalFixture();
  try {
    await configureFixture(root, {
      layers: [
        { id: "orient", label: "Orient", description: "Orientation", paths: ["docs/product.md", "docs/capabilities.md", "docs/adoption.md", "docs/overview.md"] },
        { id: "system", label: "System", description: "System", paths: ["docs/architecture.md"], prefixes: ["docs/architecture"] },
        { id: "reference", label: "Reference", description: "Reference", fallback: true },
      ],
      records: { enabled: false, layer: "system", pointers: [{ folder: "docs/decisions", id_prefix: "ADR", purpose: "Accepted architecture decisions, appended and superseded, never rewritten." }] },
    });
    await mkdir(path.join(root, "docs/decisions"), { recursive: true });
    await writeFile(path.join(root, "docs/product.md"), "# Product\n\nThe shape follows ADR-0001.\n");
    await writeFile(path.join(root, "docs/architecture.md"), "# Architecture\n\nBody.\n");
    await writeFile(path.join(root, "docs/decisions/ADR-0001-example.md"), "---\nid: ADR-0001\n---\n\n# Example decision\n");
    commitFixture(root, "scaffold a project with one decision");
    runAdapter(root);
    const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
    assert.deepEqual(evidence.pages.map((page) => page.route).sort(), ["orient/product", "system/architecture"]);
    assert.equal((await readFile(path.join(root, "public/llms.txt"), "utf8")).includes("ADR-0001"), false);
    const pointer = await readFile(path.join(root, "src/content/docs/system/records.md"), "utf8");
    assert.match(pointer, /\| `docs\/decisions` \| Accepted architecture decisions, appended and superseded, never rewritten\\\. \| 1 \| `docs\/decisions` \|/);
    assert.match(pointer, /^sidebar:\n  order: 2$/m);
    assert.match(await readFile(path.join(root, "src/content/docs/orient/product.md"), "utf8"), /<a class="portal-record-link" href="\/system\/records\/"/);
  } finally { await rm(root, treeRemoval); }
});

test("an id whose record is not a portal source resolves without dangling", async () => {
  for (const repositoryUrl of ["https://github.com/example/repo", null]) {
    const root = await portalFixture();
    try {
      await configureFixture(root, {
        repository_url: repositoryUrl,
        layers: [
          { id: "orient", label: "Orient", description: "Orientation", paths: ["docs/product.md"] },
          { id: "system", label: "System", description: "System", prefixes: ["docs/architecture"] },
          { id: "reference", label: "Reference", description: "Reference", fallback: true },
        ],
        records: {
          enabled: false,
          layer: "system",
          pointers: [{ folder: "docs/decisions", id_prefix: "ADR", purpose: "Accepted decisions." }],
        },
      });
      await mkdir(path.join(root, "docs/decisions"), { recursive: true });
      await writeFile(path.join(root, "docs/decisions/ADR-0001-first-choice.md"), "---\nid: ADR-0001\n---\n\n# First choice\n");
      await writeFile(path.join(root, "docs/guide.md"), "---\nadrs: [ADR-0001]\n---\n\n# Guide\n\nThe boundary comes from ADR-0001 and ADR-0404.\n\n## What ADR-0001 settles\n\nDetail.\n");
      commitFixture(root, "cite a record the guide does not publish");
      runAdapter(root);
      const page = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
      const target = repositoryUrl === null ? "/system/records/" : "https://github.com/example/repo/blob/";
      assert.match(page, new RegExp(`<a class="portal-record-link" href="${target}[^"]*" title="docs/decisions/ADR-0001-first-choice.md at [0-9a-f]{40}">ADR-0001</a>`));
      assert.match(page, new RegExp(`\\*\\*decision\\*\\* → \\[ADR-0001\\]\\(${target === "/system/records/" ? "/system/records/" : "https://"}`));
      assert.equal(page.includes(">ADR-0404</a>"), false);
      assert.match(page, /ADR-0404/);
      const evidence = JSON.parse(await readFile(path.join(root, ".portal/generated/evidence.json"), "utf8"));
      const guide = evidence.pages.find((item) => item.source_path === "docs/guide.md");
      assert.deepEqual(guide.relationships, [{ type: "decision", target: "ADR-0001", source_id: null }]);
    } finally { await rm(root, treeRemoval); }
  }
});

test("a heading keeps its id free of the record preview provenance", async () => {
  const root = await portalFixture();
  try {
    await mkdir(path.join(root, "docs/decisions"), { recursive: true });
    await writeFile(path.join(root, "docs/decisions/ADR-0001-first-choice.md"), "---\nid: ADR-0001\n---\n\n# First choice\n");
    await writeFile(path.join(root, "docs/guide.md"), "# Guide\n\n## What ADR-0001 settles\n\nThe body cites ADR-0001 too.\n");
    commitFixture(root, "cite a published record in a heading");
    runAdapter(root);
    const page = await readFile(path.join(root, "src/content/docs/reference/guide.md"), "utf8");
    const heading = page.split("\n").find((line) => line.startsWith("## "));
    assert.match(heading, /^## What <a href="\/system\/decisions\/ADR-0001-first-choice\/">ADR-0001<\/a> settles$/);
    assert.equal(heading.includes("role=\"tooltip\""), false);
    assert.match(page, /portal-id-preview/);
  } finally { await rm(root, treeRemoval); }
});

test("the provenance line stays one row and proves the full commit", async () => {
  const linked = await portalFixture();
  try {
    await configureFixture(linked, { repository_url: "https://github.com/example/repo" });
    await writeFile(path.join(linked, "docs/guide.md"), "# Guide\n\nBody.\n");
    commitFixture(linked, "add a guide with a provider link");
    runAdapter(linked);
    const commit = git(linked, ["rev-parse", "HEAD"]).trim();
    const page = await readFile(path.join(linked, "src/content/docs/reference/guide.md"), "utf8");
    assert.match(page, new RegExp(`<a href="https://github.com/example/repo/blob/${commit}/docs/guide.md" title="docs/guide.md at ${commit}">`));
    assert.match(page, new RegExp(`<code>${commit.slice(0, 12)}</code>`));
    assert.equal(page.includes(`built from <code>${commit}</code>`), false);
  } finally { await rm(linked, treeRemoval); }

  const unlinked = await portalFixture();
  try {
    await writeFile(path.join(unlinked, "docs/guide.md"), "# Guide\n\nBody.\n");
    commitFixture(unlinked, "add a guide without a provider link");
    runAdapter(unlinked);
    const commit = git(unlinked, ["rev-parse", "HEAD"]).trim();
    const page = await readFile(path.join(unlinked, "src/content/docs/reference/guide.md"), "utf8");
    assert.match(page, new RegExp(`built from <code>${commit}</code>`));
  } finally { await rm(unlinked, treeRemoval); }

  const unsupported = await portalFixture();
  try {
    await configureFixture(unsupported, { repository_url: "https://code.example.com/team/repo" });
    await writeFile(path.join(unsupported, "docs/guide.md"), "# Guide\n\nBody.\n");
    commitFixture(unsupported, "add a guide on a host without a blob layout");
    runAdapter(unsupported);
    const commit = git(unsupported, ["rev-parse", "HEAD"]).trim();
    const page = await readFile(path.join(unsupported, "src/content/docs/reference/guide.md"), "utf8");
    const provenance = page.match(/<div class="portal-provenance">.*<\/div>/)[0];
    assert.equal(provenance.includes("<a "), false);
    assert.match(provenance, new RegExp(`built from <code>${commit}</code>`));
  } finally { await rm(unsupported, treeRemoval); }
});

test("stage nodes hold a minimum width, wrap on words, and stack at phone width", async () => {
  const css = await readFile(path.join(starterRoot, "src/styles/portal.css"), "utf8");
  assert.match(css, /\.portal-stage-flow \{[^}]*flex-wrap: wrap;/);
  assert.match(css, /\.portal-stage-group \{[^}]*flex: 1 1 8rem;[^}]*min-inline-size: 8rem;/s);
  assert.match(css, /\.portal-stage-node \.k \{[^}]*overflow-wrap: break-word;\s*word-break: normal;/s);
  assert.match(css, /@media \(max-width: 50rem\) \{\s*\.portal-stage-flow \{ flex-direction: column;/);
  assert.equal(css.includes("overflow-wrap: anywhere"), false);
});

test("the records switch is closed, bounded and consistent with the layers", () => {
  const layers = [
    { id: "orient", label: "Orient", description: "Orientation", paths: ["docs/product.md"] },
    { id: "system", label: "System", description: "System", prefixes: ["docs/architecture"] },
    { id: "records", label: "Records", description: "Records", prefixes: ["project-management"] },
    { id: "reference", label: "Reference", description: "Reference", fallback: true },
  ];
  const pointer = { folder: "project-management", id_prefix: "TSK", purpose: "Units of work." };
  assert.deepEqual(validateRecordsSwitch(undefined, layers), { enabled: false, layer: null, pointers: [] });
  assert.deepEqual(validateRecordsSwitch({ enabled: false, layer: "system", pointers: [pointer] }, layers.slice(0, 2).concat(layers[3])), {
    enabled: false, layer: "system", pointers: [pointer],
  });
  for (const [records, message] of [
    [{ enabled: "no" }, /records\.enabled must be boolean/],
    [{ enabled: false, why: true }, /unknown records key why/],
    [{ enabled: false, layer: "absent", pointers: [pointer] }, /records\.layer must name a configured layer/],
    [{ enabled: true, layer: "system", pointers: [pointer] }, /records\.enabled false/],
    [{ enabled: false, pointers: [pointer] }, /records\.layer to place their pointer page/],
    [{ enabled: false, layer: "system", pointers: [{ ...pointer, id_prefix: "XYZ" }] }, /id_prefix must be one of/],
    [{ enabled: false, layer: "system", pointers: [pointer, pointer] }, /duplicate records pointer folder/],
    [{ enabled: false, layer: "system", pointers: [pointer] }, /layer records publishes only record folders/],
  ]) {
    assert.throws(() => validateRecordsSwitch(records, layers), message);
  }
});

async function waitUntil(predicate, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`condition was not met within ${timeoutMs}ms`);
}

// A tick file is rewritten in place, so one read can land between the
// truncate and the write and see an empty file. Wait for a new, non-empty
// value instead of comparing two samples taken 100 ms apart.
async function assertTicking(file) {
  const before = await readFile(file, "utf8");
  await waitUntil(async () => {
    const now = await readFile(file, "utf8");
    return now !== "" && now !== before;
  });
}

function pngHeader(width, height) {
  const bytes = Buffer.alloc(24);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(bytes);
  bytes.writeUInt32BE(13, 8);
  bytes.write("IHDR", 12, "ascii");
  bytes.writeUInt32BE(width, 16);
  bytes.writeUInt32BE(height, 20);
  return bytes;
}

// The committed list of the runtime's inline scripts names the lockfile it
// was built from. This checkout's list matches its lockfile, and the check
// workflow fails before running anything when a lockfile-only bump leaves the
// list stale, naming the regeneration to run.
test("the check workflow fails on a runtime script list built from another lockfile", { timeout: 120_000 }, async () => {
  assert.equal(await lockDigestFailure(starterRoot), null);
  const root = await selfContainedPortalFixture();
  try {
    assert.equal(await lockDigestFailure(root), null);
    await writeFile(path.join(root, "package-lock.json"), `${await readFile(path.join(root, "package-lock.json"), "utf8")}\n`);
    const stale = await lockDigestFailure(root);
    assert.match(stale, /^scripts\/runtime-scripts\.json was built from another package-lock\.json \(recorded [0-9a-f]{12}, current [0-9a-f]{12}\); regenerate it: /);
    assert.ok(stale.endsWith(REGENERATE));
    const result = spawnSync(process.execPath, ["scripts/workflow.mjs", "check"], { cwd: root, encoding: "utf8", env: hardenedChildEnvironment() });
    assert.notEqual(result.status, 0);
    assert.ok(result.stderr.includes(stale), result.stderr);
  } finally { await rm(root, treeRemoval); }
});
