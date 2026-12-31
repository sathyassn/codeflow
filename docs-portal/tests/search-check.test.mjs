// The search check of the build tries words of the portal's own pages. A word
// that touches punctuation, such as `Ready.`, is tried without it.
import assert from "node:assert/strict";
import { access, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { assertSearchIndex, collectBuiltArtifacts } from "../scripts/publication.mjs";
import { runBuildWithSearchIndexCheck } from "../scripts/workflow.mjs";

const removal = { recursive: true, force: true, maxRetries: 10, retryDelay: 100 };

// Stands in for Pagefind's script: like it, this one reads the index beside it
// through fetch. It finds a page when the page's text holds the word.
const SEARCH_SCRIPT = `const base = import.meta.url.slice(0, -"pagefind.js".length);
export async function search(word) {
  const data = async () => JSON.parse((await (await fetch(base + "fragment/en_page.pf_fragment")).text()).slice(12));
  return { results: (await data()).content.includes(word) ? [{ id: "en_page", data }] : [] };
}
`;

async function writeFixtureSite(dist, content, { emptyEntry = false, searchScript = SEARCH_SCRIPT } = {}) {
  await mkdir(path.join(dist, "orient/product"), { recursive: true });
  await writeFile(path.join(dist, "orient/product/index.html"), "<h1>Fixture</h1>");
  const files = {
    "pagefind.js": searchScript,
    "pagefind-entry.json": emptyEntry ? "" : JSON.stringify({ version: "1.5.2", languages: { en: { hash: "en_1", wasm: "en", page_count: 1 } } }),
    "pagefind.en_1.pf_meta": "meta",
    "wasm.en.pagefind": "wasm",
    "fragment/en_page.pf_fragment": `pagefind_dcd${JSON.stringify({ url: "/orient/product/", content })}`,
  };
  for (const [file, text] of Object.entries(files)) {
    const target = path.join(dist, "pagefind", file);
    await mkdir(path.dirname(target), { recursive: true });
    await writeFile(target, text);
  }
}

async function judge(content) {
  const dist = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-words-"));
  try {
    await writeFixtureSite(dist, content);
    await assertSearchIndex(dist, await collectBuiltArtifacts(dist), true);
  } finally {
    await rm(dist, removal);
  }
}

test("a word next to punctuation is tried without it", async () => {
  await judge("Ready.");
  await judge("(Ready)");
  await judge("“Ready!”");
});

test("a word with punctuation inside it is left out", async () => {
  await assert.rejects(judge("read-only."), /names the language en, but no page of it holds a word/);
  await judge("read-only. Ready.");
});

test("a page without a letter or digit still gives no word", async () => {
  await assert.rejects(judge(" - . "), /names the language en, but no page of it holds a word/);
});

test("an empty search index file retries the build once from a clean dist and passes", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-retry-ok-"));
  try {
    const dist = path.join(root, "dist");
    const logs = [];
    let builds = 0;
    await runBuildWithSearchIndexCheck({
      root,
      search: true,
      log: (line) => logs.push(line),
      runBuild: async () => {
        builds += 1;
        if (builds === 1) {
          await writeFixtureSite(dist, "Ready.", { emptyEntry: true });
          await writeFile(path.join(dist, "stale-from-first.txt"), "stale");
        } else {
          await assert.rejects(access(path.join(dist, "stale-from-first.txt")));
          await writeFixtureSite(dist, "Ready.", { emptyEntry: false });
        }
      },
    });
    assert.equal(builds, 2);
    assert.equal(logs.length, 1);
    assert.ok(logs[0].includes("dist/pagefind/pagefind-entry.json"), logs[0]);
    assert.ok(logs[0].includes("is empty"), logs[0]);
  } finally {
    await rm(root, removal);
  }
});

test("an empty search index file twice fails without a third build", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-retry-fail-"));
  try {
    const dist = path.join(root, "dist");
    const logs = [];
    let builds = 0;
    await assert.rejects(
      runBuildWithSearchIndexCheck({
        root,
        search: true,
        log: (line) => logs.push(line),
        runBuild: async () => {
          builds += 1;
          await writeFixtureSite(dist, "Ready.", { emptyEntry: true });
        },
      }),
      /the search index is not usable: dist\/pagefind\/pagefind-entry\.json is empty/,
    );
    assert.equal(builds, 2);
    assert.equal(logs.length, 1);
    assert.ok(logs[0].includes("dist/pagefind/pagefind-entry.json"), logs[0]);
  } finally {
    await rm(root, removal);
  }
});

test("the search worker does not inherit non-allowlisted environment variables", async () => {
  const probeKey = "CODEFLOW_TEST_PORTAL_WORKER_PROBE";
  const previous = process.env[probeKey];
  process.env[probeKey] = "non-allowlisted-probe-value";
  const root = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-env-"));
  try {
    const dist = path.join(root, "dist");
    const envCheckingScript = `${SEARCH_SCRIPT}
if (process.env.${probeKey} !== undefined) {
  throw new Error("worker inherited non-allowlisted environment variable");
}
if (typeof process.env.PATH !== "string" || process.env.PATH.length === 0) {
  throw new Error("worker is missing PATH");
}
`;
    await runBuildWithSearchIndexCheck({
      root,
      search: true,
      log: () => {},
      runBuild: async () => {
        await writeFixtureSite(dist, "Ready.", { searchScript: envCheckingScript });
      },
    });
    await assertSearchIndex(dist, await collectBuiltArtifacts(dist), true);
  } finally {
    if (previous === undefined) delete process.env[probeKey];
    else process.env[probeKey] = previous;
    await rm(root, removal);
  }
});
