// The search check of the build tries words of the portal's own pages. A word
// that touches punctuation, such as `Ready.`, is tried without it.
import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { assertSearchIndex, collectBuiltArtifacts } from "../scripts/publication.mjs";

const removal = { recursive: true, force: true, maxRetries: 10, retryDelay: 100 };

// Stands in for Pagefind's script: like it, this one reads the index beside it
// through fetch. It finds a page when the page's text holds the word.
const SEARCH_SCRIPT = `const base = import.meta.url.slice(0, -"pagefind.js".length);
export async function search(word) {
  const data = async () => JSON.parse((await (await fetch(base + "fragment/en_page.pf_fragment")).text()).slice(12));
  return { results: (await data()).content.includes(word) ? [{ id: "en_page", data }] : [] };
}
`;

async function judge(content) {
  const dist = await mkdtemp(path.join(os.tmpdir(), "codeflow-portal-search-words-"));
  try {
    await mkdir(path.join(dist, "orient/product"), { recursive: true });
    await writeFile(path.join(dist, "orient/product/index.html"), "<h1>Fixture</h1>");
    const files = {
      "pagefind.js": SEARCH_SCRIPT,
      "pagefind-entry.json": JSON.stringify({ version: "1.5.2", languages: { en: { hash: "en_1", wasm: "en", page_count: 1 } } }),
      "pagefind.en_1.pf_meta": "meta",
      "wasm.en.pagefind": "wasm",
      "fragment/en_page.pf_fragment": `pagefind_dcd${JSON.stringify({ url: "/orient/product/", content })}`,
    };
    for (const [file, text] of Object.entries(files)) {
      const target = path.join(dist, "pagefind", file);
      await mkdir(path.dirname(target), { recursive: true });
      await writeFile(target, text);
    }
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
