import assert from "node:assert/strict";
import test from "node:test";
import { storedNotes } from "./stored-notes.mjs";

const KEY = "cf-present-draft:one";

// A stand-in for the page: its storage is a Map, and like a browser it asks
// the condition again until it holds or the limit is reached. The limit is
// counted in looks here, never in time.
function pageWith(bodies) {
  const storage = new Map();
  const run = (work, argument) => {
    globalThis.sessionStorage = { getItem: (key) => storage.get(key) ?? null };
    try { return work(argument); } finally { delete globalThis.sessionStorage; }
  };
  const page = {
    looks: 0,
    afterLook: () => {},
    store: (notes) => { storage.set(KEY, JSON.stringify({ notes: notes.map((body) => ({ body })) })); },
    storeText: (text) => { storage.set(KEY, text); },
    drop: () => { storage.delete(KEY); },
    evaluate: async (work, argument) => run(work, argument),
    async waitForFunction(work, argument, { timeout }) {
      while (page.looks < timeout) {
        page.looks += 1;
        if (run(work, argument)) return;
        page.afterLook(page.looks);
        await new Promise((resolve) => { setImmediate(resolve); });
      }
      throw new Error("page.waitForFunction: Timeout exceeded.");
    },
  };
  if (bodies) page.store(bodies);
  return page;
}

test("the wait accepts a draft the page stores after the first look", async () => {
  const page = pageWith(["Sent note.", "Held note."]);
  page.afterLook = (looks) => { if (looks === 3) page.store(["Held note."]); };
  await storedNotes(page, "one", ["Held note."], "the held note left the draft", 50);
  assert.equal(page.looks, 4);
});

test("the wait accepts a draft the page drops after the first look", async () => {
  const page = pageWith(["Held note."]);
  page.afterLook = (looks) => { if (looks === 3) page.drop(); };
  await storedNotes(page, "one", null, "kept after submit", 50);
  assert.equal(page.looks, 4);
});

test("a stored null is not an absent draft", async () => {
  for (const wanted of [null, ["Held note."]]) {
    const page = pageWith(null);
    page.storeText("null");
    await assert.rejects(storedNotes(page, "one", wanted, "kept after submit", 20), /kept after submit: wanted .*, stored null$/);
    assert.equal(page.looks, 20);
  }
});

test("a draft that never becomes the wanted one fails and names what is stored", async () => {
  for (const [stored, wanted] of [
    [["Sent note.", "Held note."], ["Held note."]],
    [["Sent note."], ["Held note."]],
    [null, ["Held note."]],
    [["Held note."], null],
  ]) {
    await assert.rejects(storedNotes(pageWith(stored), "one", wanted, "the held note left the draft", 20), (error) => {
      assert.ok(error.message.startsWith(`the held note left the draft: wanted ${JSON.stringify(wanted)}, stored `), error.message);
      assert.ok(error.message.includes(stored ? stored[0] : "null"), error.message);
      return true;
    });
  }
});
