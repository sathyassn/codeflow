// What the review draft and the browser hold of a form answer, without a
// browser: the page's own code runs on a small stand-in for its document.
// `check:drafts` proves the same through the real page.
import assert from "node:assert/strict";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Bundles page code and imports a fresh copy of it: the forms of a page are kept in the module. */
let copies = 0;
async function load(contents) {
  const result = await build({
    absWorkingDir: webRoot,
    stdin: { contents, resolveDir: webRoot, loader: "ts" },
    bundle: true, write: false, format: "esm", platform: "browser",
    jsx: "automatic", jsxImportSource: "preact", loader: { ".css": "empty", ".woff2": "empty", ".LICENSE": "text" },
  });
  copies += 1;
  return import(`data:text/javascript;base64,${Buffer.from(`${result.outputFiles[0].text}\n// ${copies}`).toString("base64")}`);
}

// The part of an element the form code reads, with the selectors it uses.
const camel = (name) => name.replace(/-([a-z])/gu, (_, letter) => letter.toUpperCase());
class Node_ extends EventTarget {
  constructor(tag, data = {}, children = [], own = {}) {
    super();
    Object.assign(this, { tag, children, parent: null, dataset: {}, className: "", textContent: "", value: "", checked: false, disabled: false, hidden: false, type: "", classList: { toggle() {} } }, own);
    for (const [name, value] of Object.entries(data)) this.dataset[camel(name)] = value;
    for (const child of children) child.parent = this;
  }
  matches(selectors) {
    return selectors.split(",").some((selector) => {
      const parts = selector.trim().match(/^[a-z][a-z0-9]*|\.[\w-]+|\[data-[^\]]+\]|:checked/gu) ?? [];
      return parts.length > 0 && parts.every((part) => {
        if (part === ":checked") return this.checked;
        if (part.startsWith(".")) return this.className.split(" ").includes(part.slice(1));
        if (!part.startsWith("[")) return this.tag === part;
        const [, name, value] = part.match(/^\[data-([\w-]+)(?:=['"]?([^'"\]]*)['"]?)?\]$/u);
        const held = this.dataset[camel(name)];
        return held !== undefined && (value === undefined || held === value);
      });
    });
  }
  querySelectorAll(selector) {
    return this.children.flatMap((child) => [...(child.matches(selector) ? [child] : []), ...child.querySelectorAll(selector)]);
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
  closest(selector) { return this.matches(selector) ? this : this.parent?.closest(selector) ?? null; }
  focus() {}
}

const text = (id) => new Node_("div", { "cf-field": id, "cf-field-kind": "text" }, [new Node_("input", { "cf-value": "" })]);
const choice = (id, options) => new Node_("div", { "cf-field": id, "cf-field-kind": "choice" },
  options.map((value) => new Node_("input", { "cf-value": "" }, [], { type: "radio", value })));
function formNode(id) {
  return new Node_("article", { "cf-form": id, "cf-form-digest": "d1" }, [
    new Node_("h3", {}, [], { textContent: id }),
    text("days"), text("contact"), choice("home", ["local", "repo"]),
    new Node_("div", {}, [new Node_("textarea", { "cf-decline-reason": "" })], { className: "cf-form__decline" }),
    ...["submit", "decline", "resend"].map((action) => new Node_("button", { "cf-form-action": action })),
    new Node_("p", { "cf-form-state": "" }),
  ]);
}

/** A page with the forms `ids`; answers are given by the test, by form. */
async function pageWith(...ids) {
  const module = await load('export * from "./src/forms.ts";');
  const forms = Object.fromEntries(ids.map((id) => [id, formNode(id)]));
  const root = new Node_("main", {}, Object.values(forms));
  const pending = new Map();
  globalThis.fetch = (_path, { body }) => new Promise((resolvePromise, reject) => { pending.set(JSON.parse(body).form_id, { resolve: resolvePromise, reject }); });
  module.enhanceForms(root, { session_id: "s", revision: 1 });
  const settle = async () => { for (let turn = 0; turn < 5; turn += 1) await new Promise((done) => { setImmediate(done); }); };
  const saves = [];
  root.addEventListener(module.FORM_DRAFT_EVENT, () => saves.push(module.formDrafts()));
  return {
    module, saves,
    control: (form, field) => forms[form].querySelector(`[data-cf-field='${field}']`).querySelector("[data-cf-value]"),
    options: (form) => forms[form].querySelectorAll("input[data-cf-value]").filter((input) => input.type === "radio"),
    reason: (form) => forms[form].querySelector("[data-cf-decline-reason]"),
    state: (form) => forms[form].dataset.cfFormState,
    press: (form, action) => forms[form].querySelector(`button[data-cf-form-action='${action}']`).dispatchEvent(new Event("click")),
    answer: async (form, status, body) => { pending.get(form).resolve({ status, text: async () => JSON.stringify(body) }); await settle(); },
    fail: async (form) => { pending.get(form).reject(new Error("connection lost")); await settle(); },
  };
}

test("an answer on its way stays in the draft until its own receipt", async () => {
  const page = await pageWith("a", "b");
  page.control("a", "days").value = "45";
  page.control("b", "days").value = "7";
  page.press("a", "submit");
  page.press("b", "submit");
  await page.answer("b", 200, { answer_id: "b1", revision: 1, state: "stored" });
  assert.equal(page.state("b"), "stored");
  assert.deepEqual(Object.keys(page.saves.at(-1)), ["a:d1"], "the draft saved with the other form's receipt lost the answer on its way");
  assert.equal(page.saves.at(-1)["a:d1"].values.days, "45");
  const before = page.saves.length;
  await page.fail("a");
  assert.equal(page.state("a"), "failed");
  assert.ok(page.saves.length > before, "the draft is not saved again after the failed send");
  assert.equal(page.saves.at(-1)["a:d1"].values.days, "45");
  page.press("a", "resend");
  await page.answer("a", 200, { answer_id: "a1", revision: 1, state: "stored" });
  assert.deepEqual(page.saves.at(-1), {}, "a stored answer stays in the draft");
});

test("an answer refused because another page answered stays in the draft", async () => {
  const page = await pageWith("a");
  page.control("a", "days").value = "45";
  page.press("a", "submit");
  await page.answer("a", 409, { error: "answer_exists", message: "", details: { answer_id: "x1", latest_answer_id: "x1", state: "stored" } });
  assert.equal(page.state("a"), "stored");
  assert.equal(page.module.formDrafts()["a:d1"]?.values.days, "45");
});

const KEPT = { "a:d1": { values: { days: "30", contact: "kept@example.org", home: "repo" }, rationales: {}, reason: "", declining: false, label: "a", lines: [] } };

test("a draft that loads late fills in around what was typed meanwhile", async () => {
  const page = await pageWith("a");
  assert.equal(page.module.formsTouched(), false);
  page.control("a", "days").value = "60";
  page.options("a")[0].checked = true;
  assert.equal(page.module.formsTouched(), true);
  page.module.restoreFormDrafts(KEPT, true);
  assert.equal(page.control("a", "days").value, "60", "the older saved entry replaced the typed one");
  assert.deepEqual(page.options("a").map((option) => option.checked), [true, false]);
  assert.equal(page.control("a", "contact").value, "kept@example.org", "the saved entry beside it was lost");
});

test("a draft that loads late does not replace an answer sent meanwhile", async () => {
  const page = await pageWith("a");
  page.control("a", "days").value = "60";
  page.press("a", "submit");
  await page.answer("a", 200, { answer_id: "a1", revision: 1, state: "stored" });
  page.module.restoreFormDrafts(KEPT, true);
  assert.equal(page.state("a"), "stored");
  assert.equal(page.control("a", "days").value, "60");
  assert.deepEqual(page.module.formDrafts(), {});
});

test("the tab's copy of a draft holds no form answer, reason or decline text", async () => {
  const { writeDraft } = await load('export { writeDraft } from "./src/chrome.tsx";');
  const storage = new Map();
  globalThis.sessionStorage = { getItem: (key) => storage.get(key) ?? null, setItem: (key, value) => { storage.set(key, value); }, removeItem: (key) => { storage.delete(key); } };
  const forms = { "a:d1": { values: { contact: "SECRET-VALUE" }, rationales: { contact: "SECRET-WHY" }, reason: "SECRET-DECLINE", declining: true, label: "Q", lines: ["SECRET-LINE"] } };
  const empty = { revision: 1, notes: [], verdict: "", instruction: "", editor: null, attempt: null, removed: [] };
  try {
    writeDraft("one", { ...empty, forms });
    assert.equal(storage.size, 0, "a draft with only an answer left a copy in the tab");
    writeDraft("one", { ...empty, instruction: "Kept summary.", forms, notSaved: "Note: kept aside", notSavedForms: 'Answer to "Q": SECRET-LINE\nsecond line SECRET' });
    const copy = [...storage.values()].join("");
    assert.ok(copy.includes("Kept summary.") && copy.includes("Note: kept aside"), "the tab's copy lost the reviewer's other words");
    assert.ok(!copy.includes("SECRET"), `the tab's copy holds a form answer: ${copy}`);
  } finally {
    delete globalThis.sessionStorage;
  }
});

const PICTURE = { media_type: "image/jpeg", data_base64: "AAAA" };
const noteOf = (id, body, image) => ({ client_id: id, block_id: `block-${id}`, block_label: id, kind: "comment", body, ...(image ? { excerpt: { text: "quoted", image } } : {}) });
const draftOf = (parts) => ({ revision: 1, notes: [], verdict: "", instruction: "", editor: null, attempt: null, removed: [], ...parts });

test("a review found to be stored takes only its own words out of the draft", async () => {
  const { withoutSent } = await load('export { withoutSent } from "./src/chrome.tsx";');
  const attempt = { fingerprint: "f", eventId: "e1" };
  const [one, two, three] = [noteOf("1", "One."), noteOf("2", "Two."), noteOf("3", "Three.")];
  const sent = draftOf({ notes: [one, two, three], verdict: "approve", instruction: "Sent.", attempt });
  assert.deepEqual(withoutSent(sent, sent), draftOf({}), "a sent word came back");
  const added = noteOf("4", "One.", PICTURE);
  const changed = { ...two, body: "Two, changed." };
  const editor = { body: "Three, being changed.", editingId: "3", pin: null };
  const left = withoutSent({ ...sent, notes: [changed, three, added], removed: [{ note: one, index: 0 }], instruction: "New summary.", editor }, sent);
  assert.deepEqual(left, draftOf({ notes: [changed, three, added], instruction: "New summary.", editor }));
});

test("the save after a review found to be stored holds only what is new", async () => {
  const { DraftSync } = await load('export { DraftSync } from "./src/draft-store.ts";');
  globalThis.window = { setInterval() {}, setTimeout: () => 0, clearTimeout() {} };
  const bodies = [];
  let answer;
  globalThis.fetch = (_path, { body }) => {
    bodies.push(JSON.parse(body));
    if (bodies.length > 1) return Promise.resolve(Response.json({ state: "saved", version: 3 }));
    return new Promise((done) => { answer = () => done(Response.json({ state: "already_sent", version: 2 })); });
  };
  const heard = [];
  try {
    const sync = new DraftSync({ version: 1, draft: null, writer: "w" }, () => null, () => {}, () => {}, (sent) => { heard.push(sent); sync.schedule({ words: "new" }); });
    sync.schedule({ words: "sent" });
    const saved = sync.flush();
    sync.schedule({ words: "sent and new" });
    answer();
    await saved;
    assert.deepEqual(heard, [{ words: "sent" }], "the page does not hear which draft was sent");
    assert.deepEqual(bodies.map((body) => body.draft.words), ["sent", "new"], "the sent words were saved again");
    assert.equal(sync.state, "saved");
  } finally {
    delete globalThis.window;
  }
});

test("Edit here keeps each note the saved draft lacks, whole and by its own identity", async () => {
  const { notInSaved } = await load('export { notInSaved } from "./src/chrome.tsx";');
  const same = { ...noteOf("1", "Same words."), excerpt: { text: "quoted" } };
  const twin = noteOf("2", "Same words.", PICTURE);
  const older = noteOf("3", "Old text.");
  const undone = noteOf("4", "Same words.");
  const { words, notes } = notInSaved(
    draftOf({ notes: [same, twin, older], removed: [{ note: undone, index: 1 }] }),
    draftOf({ notes: [noteOf("1", "Same words.", PICTURE), noteOf("3", "New text.")] }),
  );
  assert.deepEqual(notes.map(({ note }) => note.body), ["Same words.", "Same words.", "Old text."]);
  assert.deepEqual(notes.slice(0, 2), [{ note: undone, index: 1 }, { note: twin, index: 1 }], "a note lost its place or its picture");
  assert.ok(!["1", "2", "3", "4"].includes(notes[2].note.client_id), "Undo cannot bring back a note beside its other version");
  assert.equal(words, "Removed note: Same words.\nNote: Same words.\nNote: Old text.");
});

// Before the repair the block was one text: the tab's copy cut it at its first
// form answer, and with it every word Edit here had put behind that answer.
test("Edit here behind a kept form answer leaves the new summary in the tab's copy", async () => {
  const { notInSaved, writeDraft } = await load('export { notInSaved, writeDraft } from "./src/chrome.tsx";');
  const storage = new Map();
  globalThis.sessionStorage = { getItem: (key) => storage.get(key) ?? null, setItem: (key, value) => { storage.set(key, value); }, removeItem: (key) => { storage.delete(key); } };
  const form = (line) => ({ values: {}, rationales: {}, reason: "", declining: false, label: "Q", lines: [line] });
  const saved = draftOf({ instruction: "Saved summary.", notSaved: "Note: kept before.", notSavedForms: 'Answer to "Q": SECRET-ONE' });
  const shown = draftOf({ instruction: 'New summary.\nAnswer to "Q" is still open.\nLast line.', forms: { "a:d1": form("SECRET-TWO") } });
  try {
    const { words, answers } = notInSaved(shown, saved);
    assert.equal(answers, 'Answer to "Q": SECRET-ONE\nAnswer to "Q": SECRET-TWO', "the block lost a form answer");
    writeDraft("one", { ...saved, notSaved: words, notSavedForms: answers, unsavedSince: 1 });
    const copy = JSON.parse([...storage.values()][0]);
    assert.equal(copy.notSaved, 'Note: kept before.\nSummary: New summary.\nAnswer to "Q" is still open.\nLast line.', "the tab's copy lost words of the new summary");
    assert.ok(!JSON.stringify(copy).includes("SECRET"), "the tab's copy holds a form answer");
  } finally {
    delete globalThis.sessionStorage;
  }
});

test("a restored draft that holds only a form answer is named", async () => {
  const { draftNotice } = await load('export { draftNotice } from "./src/chrome.tsx";');
  const forms = { "a:d1": { values: { days: "45" }, rationales: {}, reason: "", declining: false, label: "a", lines: ["days: 45"] } };
  assert.equal(draftNotice(draftOf({ forms }), 1), "Restored your draft.");
  assert.equal(draftNotice(draftOf({ forms }), 2), "Restored your draft of revision 1.");
  assert.equal(draftNotice(draftOf({}), 1), null);
  assert.equal(draftNotice(draftOf({ removed: [{ note: noteOf("1", "One."), index: 0 }] }), 1), "Removed notes can still be brought back with Undo.");
});
