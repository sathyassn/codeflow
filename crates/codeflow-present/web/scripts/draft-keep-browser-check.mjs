// What a reviewer wrote and did not send survives the window, `present
// close` and the end of the owning process (A1). It drives the real service
// and the isolated browser `codeflow` launches itself, as the lifecycle
// check does (a debug build adds a loopback debugging port when
// CF_PRESENT_TEST_DEBUGGING_PORT is set and runs it headless):
//
//   window      a note, a verdict and a summary; the window closes and the
//               browser quits; `present show` brings all three back
//   close       `present close`; `present show` opens the review again with
//               its draft, and the agent sees a `session_reopened` line
//   owner       the owning process ends and the service closes the session;
//               `present show` brings the draft back
//   one writer  the window opened last writes; another window turns
//               read-only at its next save or focus, keeps its words on
//               screen and sends nothing; Edit here loads the saved draft
//   not saved   a save that fails says so in the page, and closing then asks
//   private     draft.json is readable by its owner only, and no log of
//               the run holds the words
//   sent        once the review is sent, a reopened review shows no draft
//
// Not exercised here: a computer that slept past the idle limit. The idle
// rule reads `SessionStore::holds_unsent_draft`, which the Rust tests cover.
//
// Every case runs, so one failure does not hide the next. Before A1 the
// window, close, owner and not-saved cases fail; before the one-writer
// rule the one-writer and reload cases fail.
import { execFileSync, spawn } from "node:child_process";
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { codeflowBinary } from "./codeflow-binary.mjs";

const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = resolve(webRoot, "../../..");
const codeflow = codeflowBinary(repoRoot);
// limits::WINDOW_CLOSE_GRACE_SECONDS, plus one poll and a margin.
const QUIT_BOUND_MS = 15_000 + 25_000 + 20_000;
const EVENT_TIMEOUT_MS = 60_000;
const NOTE = "Kept after the window closed.";
const SUMMARY = "Name the owner of each step.";
const READ_ONLY_TEXT = "This review is open in another window. You can go on here with Edit here.";
const NOT_SAVED_TITLE = "Not saved from this window";
const SEND_NOT_SAVED_TEXT = "The review could not be saved, so it was not sent.";
const STALE_COPY_TEXT = "This copy is older than the saved draft. Another window changed it or sent it.";
const END_BLOCKED_TEXT = "The review was not ended, because this text could not be saved.";

const runRoot = await mkdtemp(join(tmpdir(), "cfdraft-"));
const project = join(runRoot, "project");
const home = join(runRoot, "home");
const taskTemp = join(runRoot, "tmp");
await Promise.all([mkdir(project), mkdir(home), mkdir(taskTemp)]);
let debuggingPort = await freePort();
const baseEnv = {
  PATH: process.env.PATH ?? "",
  LANG: process.env.LANG ?? "en_US.UTF-8",
  HOME: home,
  TMPDIR: taskTemp,
};
let owner = process.pid;
const env = () => ({ ...baseEnv, CF_PRESENT_TEST_DEBUGGING_PORT: String(debuggingPort), CF_PRESENT_OWNER_PID: String(owner) });

const failures = [];
const sessions = [];
let caseSessions = [];
let browser;
// Each case gets its own debugging port and closes the sessions it opened:
// `browser.close()` over CDP only disconnects Playwright, leaving an earlier
// case's browser listening on the port and poisoning every later case.
const runCase = async (name, work) => {
  caseSessions = [];
  debuggingPort = await freePort();
  try {
    await work();
    console.log(`PASS draft kept: ${name}`);
  } catch (error) {
    failures.push(name);
    console.log(`FAIL draft kept: ${name}: ${error.message}`);
  } finally {
    owner = process.pid;
    await browser?.close().catch(() => {});
    browser = undefined;
    for (const id of caseSessions) {
      try { run(codeflow, ["present", "close", id]); } catch { /* already closed */ }
    }
  }
};

try {
  run("git", ["init", "--quiet"]);
  const document = join(project, "review.json");
  await writeFile(document, `${JSON.stringify({
    schema_version: 1,
    title: "Draft kept",
    language: "en",
    blocks: [{ type: "narrative", id: "outcome", markdown: "What the reviewer wrote stays." }],
  }, null, 2)}\n`);

  await runCase("a closed window, then present show", async () => {
    const id = open(document);
    let page = await reviewPage();
    await writeReview(page);
    await page.close();
    await until(() => session(id).browser_pid === undefined, QUIT_BOUND_MS, "the browser to quit");
    await browser.close().catch(() => {});
    run(codeflow, ["present", "show", id]);
    browser = await connect();
    page = await reviewPage();
    await expectReview(page);
  });

  await runCase("present close, then present show", async () => {
    const id = open(document);
    const page = await reviewPage();
    await writeReview(page);
    run(codeflow, ["present", "close", id]);
    await until(() => session(id).status === "closed", 60_000, "the session to close");
    await browser.close().catch(() => {});
    run(codeflow, ["present", "show", id]);
    if (session(id).status !== "active") throw new Error("present show left the review closed");
    const reopened = run(codeflow, ["present", "responses", "list", id, "--kind", "session_reopened"]).trim();
    if (!/"kind":"session_reopened"/u.test(reopened)) throw new Error(`the agent was not told: ${reopened}`);
    browser = await connect();
    await expectReview(await reviewPage());
  });

  await runCase("the owning process ends", async () => {
    const child = spawn("sleep", ["600"], { stdio: "ignore" });
    try {
      owner = child.pid;
      const id = open(document);
      const page = await reviewPage();
      await writeReview(page);
      child.kill("SIGKILL");
      owner = process.pid;
      await until(() => session(id).status === "closed", 60_000, "the service to close the session");
      await browser.close().catch(() => {});
      run(codeflow, ["present", "show", id]);
      browser = await connect();
      await expectReview(await reviewPage());
    } finally {
      try { child.kill("SIGKILL"); } catch { /* already gone */ }
      owner = process.pid;
    }
  });

  // One window writes. Before the repairs, a second window opened only to
  // look took the writing away from the first (1); Edit here dropped the
  // words the window had not saved (2); and a window that did not write
  // could still end the review or send one (3).
  await runCase("a window opened to look takes nothing, and Edit here keeps unsaved words", async () => {
    const id = open(document);
    const first = await reviewPage();
    await saveNote(first, "From the first window.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openLookingNotes(second);
    // (1) The second window only looks: the first one still writes.
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    if (!(await second.getByTestId("note-row").allInnerTexts()).some((row) => row.includes("From the first window."))) throw new Error("the looking window does not show the saved draft");
    if (await first.getByTestId("other-window").count()) throw new Error("showing a second window made the first read-only");
    await saveNote(first, "Still the first window.");
    await waitSaved(first);
    if (await first.getByTestId("other-window").count()) throw new Error("opening a second window took the writing from the first");
    if (!(await serviceDraft(id))?.notes?.some((note) => note.body === "Still the first window.")) throw new Error("the first window's save did not reach the draft");

    // (3) A window that does not write changes nothing, also by a direct call.
    const refused = await second.evaluate(async () => {
      const call = (path, body) => fetch(path, { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json", "X-CF-Present": "1" }, body: JSON.stringify(body) });
      return [(await call("/app/api/session/end", { writer: crypto.randomUUID() })).status, (await call("/app/api/session/end", {})).status];
    });
    if (refused.join() !== "409,409") throw new Error(`a window that does not write could end the review: ${refused}`);
    if (session(id).status !== "active") throw new Error("the review was ended from a window that does not write");
    if (!await second.getByTestId("submit-all").isDisabled()) throw new Error("the looking window can send");

    // Edit here in the second window; the first turns read-only at its next
    // save. That save waits until the note is written, and its question every
    // 20 seconds gets no answer, or it could turn read-only before.
    await first.route("**/app/api/draft/writer", (route) => route.abort());
    const holdFirstSave = boundedHold("the first window's save");
    await first.route("**/app/api/draft/save", async (route) => {
      await holdFirstSave.wait();
      await route.continue();
    });
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    try {
      await saveNote(first, "Only in the first window.");
    } finally {
      holdFirstSave.release();
    }
    holdFirstSave.assertNotExpired();
    await first.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    await first.unroute("**/app/api/draft/writer");
    await first.unroute("**/app/api/draft/save");
    if (!(await first.getByTestId("note-row").allInnerTexts()).some((row) => row.includes("Only in the first window."))) throw new Error("the read-only window lost its words");
    if (await first.locator("#cf-review-instruction").getAttribute("readonly") === null) throw new Error("the summary can still be changed in the read-only window");
    await delay(1_000);
    if ((await serviceDraft(id))?.notes?.some((note) => note.body === "Only in the first window.")) throw new Error("the read-only window's words reached the draft");

    // (2) Edit here in the first window keeps its unsaved words in a block,
    // also over a reload, until the person closes it.
    await first.getByTestId("edit-here").click();
    const aside = first.getByTestId("not-saved-here");
    await aside.filter({ hasText: NOT_SAVED_TITLE }).filter({ hasText: "Only in the first window." }).waitFor({ timeout: 60_000 });
    if (!await first.getByTestId("not-saved-copy").isVisible()) throw new Error("the block has no copy button");
    await waitSaved(first);
    await first.reload({ timeout: EVENT_TIMEOUT_MS });
    await first.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(first);
    await aside.filter({ hasText: "Only in the first window." }).waitFor({ timeout: 60_000 });
    await first.getByTestId("not-saved-close").click();
    await aside.waitFor({ state: "detached", timeout: 60_000 });
    await waitSaved(first);
    await first.reload({ timeout: EVENT_TIMEOUT_MS });
    await first.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(first);
    await delay(1_000);
    if (await aside.count()) throw new Error("the closed block came back");

    // The other window learns at the focus that it no longer writes.
    await second.evaluate(() => window.dispatchEvent(new Event("focus")));
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
  });

  // Ends of one writer, second round.
  // (E1) Before the repair a duplicated tab copied the writer id with the
  // tab's storage, and both tabs saved over each other.
  await runCase("a duplicated tab only looks, and a reload keeps writing", async () => {
    const id = open(document);
    const page = await reviewPage();
    await saveNote(page, "From the first tab.");
    await waitSaved(page);
    const storage = await page.evaluate(() => Object.fromEntries(Object.entries(sessionStorage)));
    const copy = await page.context().newPage();
    copy.setDefaultTimeout(EVENT_TIMEOUT_MS);
    copy.setDefaultNavigationTimeout(EVENT_TIMEOUT_MS);
    await copy.addInitScript((items) => {
      for (const [key, value] of Object.entries(items)) sessionStorage.setItem(key, value);
    }, storage);
    await copy.goto(page.url(), { timeout: EVENT_TIMEOUT_MS });
    await copy.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(copy);
    await copy.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    await saveNote(page, "The first tab still writes.");
    await waitSaved(page);
    if (await page.getByTestId("other-window").count()) throw new Error("the duplicated tab took the writing");
    await copy.close();
    // A reload with a change not saved yet says goodbye with that save, and
    // the reloaded page writes at once.
    await saveNote(page, "Typed just before the reload.");
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    await delay(1_000);
    if (await page.getByTestId("other-window").count()) throw new Error("the reloaded page lost the writing");
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    for (const body of ["From the first tab.", "The first tab still writes.", "Typed just before the reload."]) {
      if (!bodies.includes(body)) throw new Error(`the draft lost "${body}": ${JSON.stringify(bodies)}`);
    }
  });

  // (E2) Before the repair Edit here left out a note whose save failed and
  // that stood in Undo.
  await runCase("Edit here keeps a removed note that was never saved", async () => {
    const id = open(document);
    const first = await reviewPage();
    await saveNote(first, "Saved before.");
    await waitSaved(first);
    await first.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(first, "Failed, then removed.");
    await first.getByTestId("note-remove").last().click();
    await first.getByTestId("undo-bar").waitFor({ timeout: 60_000 });
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openNotes(second);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await first.unroute("**/app/api/draft/save");
    await first.evaluate(() => window.dispatchEvent(new Event("focus")));
    await first.getByTestId("other-window").waitFor({ timeout: 60_000 });
    await first.getByTestId("edit-here").click();
    await first.getByTestId("not-saved-here").filter({ hasText: "Removed note: Failed, then removed." }).waitFor({ timeout: 60_000 });
  });

  // Before the repair Edit here kept only the text of an unsaved note, and
  // not even that when a saved note had the same text.
  await runCase("Edit here keeps an unsaved note whole beside a saved one with the same text", async () => {
    const id = open(document);
    const first = await reviewPage();
    await saveNote(first, "Same words.");
    await waitSaved(first);
    await first.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(first, "Same words.");
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openNotes(second);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await second.close();
    await first.unroute("**/app/api/draft/save");
    await first.evaluate(() => window.dispatchEvent(new Event("focus")));
    await first.getByTestId("other-window").waitFor({ timeout: 60_000 });
    await first.getByTestId("edit-here").click();
    await first.getByTestId("not-saved-here").filter({ hasText: "Note: Same words." }).waitFor({ timeout: 60_000 });
    await first.getByTestId("undo-remove").click();
    await until(async () => await first.getByTestId("note-row").count() === 2, 60_000, "the note to come back beside the other");
    await waitSaved(first);
    const notes = (await serviceDraft(id))?.notes ?? [];
    if (notes.length !== 2 || notes[0].client_id === notes[1].client_id) throw new Error(`the draft does not hold both notes: ${notes.map((note) => note.client_id)}`);
    if (!notes.every((note) => note.excerpt?.image && note.region_selector)) throw new Error("a note lost its picture or its place");
  });

  // Before the repair the answer "already sent" also cleared what was
  // written after the draft it names.
  await runCase("a review found to be stored leaves what was written since", async () => {
    const id = open(document);
    const page = await reviewPage();
    await saveNote(page, "Sent once.");
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    await waitSaved(page);
    let answerLost = false;
    await page.route("**/app/api/reviews", async (route) => {
      await route.fetch();
      await route.abort();
      answerLost = true;
    });
    await page.getByTestId("submit-all").click();
    await until(() => run(codeflow, ["present", "responses", "list", id, "--kind", "review"]).trim().split("\n").filter(Boolean).length === 1, 60_000, "the review to be stored");
    await until(() => answerLost, 60_000, "the answer to be lost");
    await page.unroute("**/app/api/reviews");
    const holdSave = boundedHold("the save of the sent words");
    let held = false;
    await page.route("**/app/api/draft/save", async (route) => {
      if (!held && JSON.parse(route.request().postData() ?? "{}").send_id) {
        held = true;
        await holdSave.wait();
      }
      await route.continue();
    });
    const summary = page.locator("#cf-review-instruction");
    try {
      // Changed and changed back: the draft holds exactly the sent words again.
      await summary.fill("x");
      await summary.fill("");
      await until(() => held, 60_000, "the save of the sent words");
      await summary.fill("Written after the send.");
    } finally {
      holdSave.release();
    }
    await until(async () => await page.getByTestId("note-row").filter({ hasText: "Sent once." }).count() === 0, 60_000, "the sent note to go");
    holdSave.assertNotExpired();
    await waitSaved(page);
    if (await summary.inputValue() !== "Written after the send.") throw new Error("the new summary was cleared with the sent review");
    const kept = await serviceDraft(id);
    if (kept?.instruction !== "Written after the send." || kept.notes.length) throw new Error(`the draft is not what was written since: ${JSON.stringify(kept)}`);
  });

  // (E3) Before the repair Submit sent the review even when saving its
  // send id had failed.
  await runCase("Submit does not send when the draft cannot be saved", async () => {
    const id = open(document);
    const page = await reviewPage();
    await saveNote(page, "Kept, not sent.");
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    await waitSaved(page);
    await page.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await page.getByTestId("submit-all").click();
    await page.getByTestId("toast").filter({ hasText: SEND_NOT_SAVED_TEXT }).waitFor({ timeout: 60_000 });
    await delay(1_000);
    if (run(codeflow, ["present", "responses", "list", id, "--kind", "review"]).trim()) throw new Error("the review was sent though its draft was not saved");
    if (!(await page.getByTestId("note-row").allInnerTexts()).some((row) => row.includes("Kept, not sent."))) throw new Error("the words are gone");
    await page.unroute("**/app/api/draft/save");
    await page.getByTestId("submit-all").click();
    await until(() => run(codeflow, ["present", "responses", "list", id, "--kind", "review"]).trim() !== "", 60_000, "the review to be sent on the second try");
  });

  // (E4) Before the repair End review with an unsent form answer cleared
  // the whole saved draft, the block "Not saved from this window" too.
  await runCase("End review names the block of unsaved words and keeps it", async () => {
    const id = open(await formsDocument());
    const page = await reviewPage();
    await page.evaluate(async () => {
      const call = (path, body) => fetch(path, { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json", "X-CF-Present": "1" }, body: JSON.stringify(body) });
      const { version, writer } = await (await call("/app/api/draft/claim", { force: true })).json();
      const saved = await call("/app/api/draft/save", { writer, base_version: version, draft: { revision: 1, notes: [], verdict: "", instruction: "", notSaved: "Note: Kept aside." } });
      if (!saved.ok) throw new Error(`the planted draft was not saved: ${saved.status}`);
      await call("/app/api/draft/release", { writer });
    });
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    await page.getByTestId("not-saved-here").waitFor({ timeout: 60_000 });
    await page.locator("article[data-cf-form='store-choice'] [data-cf-field='keep-days'] input").fill("30");
    let question = "";
    page.once("dialog", (dialog) => { question = dialog.message(); void dialog.accept(); });
    await page.getByTestId("end-review").click();
    await until(() => session(id).status === "closed", 60_000, "the review to end");
    if (!question.includes(NOT_SAVED_TITLE)) throw new Error(`End review did not name the block: ${question}`);
    const kept = await serviceDraft(id);
    if (kept?.notSaved !== "Note: Kept aside.") throw new Error(`the block was cleared: ${JSON.stringify(kept)}`);
  });

  // (F1) Before the repair End review went on when the block "Not saved
  // from this window" could not be saved, and the text was gone.
  await runCase("End review does not close while the block of unsaved words is not saved", async () => {
    const id = open(document);
    const first = await reviewPage();
    await first.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(first, "Not saved yet.");
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openNotes(second);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await second.close();
    await first.evaluate(() => window.dispatchEvent(new Event("focus")));
    await first.getByTestId("other-window").waitFor({ timeout: 60_000 });
    await first.getByTestId("edit-here").click();
    await first.getByTestId("not-saved-here").filter({ hasText: "Not saved yet." }).waitFor({ timeout: 60_000 });
    first.once("dialog", (dialog) => void dialog.accept());
    await first.getByTestId("end-review").click();
    await first.getByTestId("end-blocked").filter({ hasText: END_BLOCKED_TEXT }).waitFor({ timeout: 60_000 });
    if (session(id).status !== "active") throw new Error("the review ended though its unsaved text was not saved");
    if (!await first.getByTestId("not-saved-copy").isVisible()) throw new Error("there is no way to copy the text");
    await first.getByTestId("end-without-text").click();
    await until(() => session(id).status === "closed", 60_000, "the review to end without the text");
  });

  // (F3) Before the repair "End without this text" also dropped a form
  // answer typed after it appeared, without the End review question.
  await runCase("End without this text drops only that text", async () => {
    const id = open(await formsDocument());
    const first = await reviewPage();
    await first.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(first, "Not saved yet.");
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openNotes(second);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await second.close();
    await first.evaluate(() => window.dispatchEvent(new Event("focus")));
    await first.getByTestId("other-window").waitFor({ timeout: 60_000 });
    await first.getByTestId("edit-here").click();
    await first.getByTestId("not-saved-here").filter({ hasText: "Not saved yet." }).waitFor({ timeout: 60_000 });
    first.once("dialog", (dialog) => void dialog.accept());
    await first.getByTestId("end-review").click();
    await first.getByTestId("end-blocked").waitFor({ timeout: 60_000 });
    const field = first.locator("article[data-cf-form='store-choice'] [data-cf-field='keep-days'] input");
    await field.fill("45");
    let question = "";
    first.once("dialog", (dialog) => { question = dialog.message(); void dialog.dismiss(); });
    await first.getByTestId("end-without-text").click();
    await until(() => question !== "", 60_000, "the End review question");
    if (!question.includes("not sent")) throw new Error(`the question does not name the form answer: ${question}`);
    await delay(1_000);
    if (session(id).status !== "active") throw new Error("the review ended though the person said no");
    if (await field.inputValue() !== "45") throw new Error("the new form answer is gone");
  });

  // (F2) Before the repair a duplicated tab restored its old copy after the
  // original had sent the review, as unsent work, and sent it again.
  await runCase("a duplicated tab's copy of a sent draft is not unsent work", async () => {
    const id = open(document);
    const page = await reviewPage();
    await page.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(page, "Sent from the first tab.");
    await page.getByTestId("draft-save-state").filter({ hasText: "Your draft is not saved yet." }).waitFor({ timeout: 60_000 });
    const storage = await page.evaluate(() => Object.fromEntries(Object.entries(sessionStorage)));
    const copy = await page.context().newPage();
    copy.setDefaultTimeout(EVENT_TIMEOUT_MS);
    copy.setDefaultNavigationTimeout(EVENT_TIMEOUT_MS);
    await copy.addInitScript((items) => {
      for (const [key, value] of Object.entries(items)) sessionStorage.setItem(key, value);
    }, storage);
    await copy.goto(page.url(), { timeout: EVENT_TIMEOUT_MS });
    await copy.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await page.unroute("**/app/api/draft/save");
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    await page.getByTestId("submit-all").click();
    const reviews = () => run(codeflow, ["present", "responses", "list", id, "--kind", "review"]).trim().split("\n").filter(Boolean).length;
    await until(() => reviews() === 1, 60_000, "the first tab's review");
    await page.close();
    await delay(1_000);
    await copy.reload({ timeout: EVENT_TIMEOUT_MS });
    await copy.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(copy);
    await copy.getByTestId("other-window").filter({ hasText: STALE_COPY_TEXT }).waitFor({ timeout: 60_000 });
    if (!await copy.getByTestId("submit-all").isDisabled()) throw new Error("the old copy can be sent again");
    await copy.getByTestId("edit-here").click();
    await copy.getByTestId("not-saved-here").filter({ hasText: "Sent from the first tab." }).waitFor({ timeout: 60_000 });
    if ((await copy.getByTestId("note-row").allInnerTexts()).some((row) => row.includes("Sent from the first tab."))) throw new Error("the sent note is back as an unsent note");
    await saveNote(copy, "A new note after the send.");
    await waitSaved(copy);
    if (!(await serviceDraft(id))?.notes?.some((note) => note.body === "A new note after the send.")) throw new Error("a new note cannot be written");
    if (reviews() !== 1) throw new Error("the review was sent twice");
  });

  // (4) Before the repair, when the browser lost the answer to a stored
  // review, the words came back and could be sent twice.
  await runCase("a stored review whose answer was lost does not come back", async () => {
    const id = open(document);
    const page = await reviewPage();
    await saveNote(page, "Sent once.");
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    await waitSaved(page);
    let answerLost = false;
    await page.route("**/app/api/reviews", async (route) => {
      await route.fetch();
      await route.abort();
      answerLost = true;
    });
    await page.getByTestId("submit-all").click();
    await until(() => run(codeflow, ["present", "responses", "list", id, "--kind", "review"]).trim().split("\n").filter(Boolean).length === 1, 60_000, "the review to be stored");
    await until(() => answerLost, 60_000, "the answer to be lost");
    await page.unroute("**/app/api/reviews");
    await delay(1_000);
    const kept = await serviceDraft(id);
    if (kept?.notes?.length) throw new Error(`the stored review left its words in the draft: ${JSON.stringify(kept)}`);
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    await delay(1_000);
    if ((await page.getByTestId("note-row").allInnerTexts()).some((row) => row.includes("Sent once."))) throw new Error("the stored review came back after the reload");
    const reviews = run(codeflow, ["present", "responses", "list", id, "--kind", "review"]).trim().split("\n").filter(Boolean);
    if (reviews.length !== 1) throw new Error(`the review was stored ${reviews.length} times`);
  });

  // (5) Before the repair a save that arrived with its answer lost made the
  // next save of the same window count as another window's.
  await runCase("a save whose answer was lost is saved again", async () => {
    const id = open(document);
    const page = await reviewPage();
    let lost = 0;
    await page.route("**/app/api/draft/save", async (route) => {
      if (lost++ === 0) {
        await route.fetch();
        await route.abort();
      } else {
        await route.continue();
      }
    });
    await saveNote(page, "Its answer was lost.");
    await delay(1_000);
    await saveNote(page, "Saved after the lost answer.");
    await waitSaved(page);
    if (await page.getByTestId("other-window").count()) throw new Error("the window was called another window");
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    for (const body of ["Its answer was lost.", "Saved after the lost answer."]) {
      if (!bodies.includes(body)) throw new Error(`the draft lost "${body}": ${JSON.stringify(bodies)}`);
    }
  });

  // (6) A form answer whose save failed comes back through the service's
  // draft, which the page saves as it goes. While the save fails, browser
  // storage holds the note and none of the answers or reasons (SPC-014),
  // also after Edit here listed an answer among the unsaved words.
  await runCase("no form answer enters browser storage", async () => {
    const id = open(await formsDocument());
    const page = await reviewPage();
    await page.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    const form = page.locator("article[data-cf-form='store-choice']");
    await form.locator("[data-cf-field='contact'] input").fill("typed@example.org");
    await form.locator("[data-cf-field='home'] [data-cf-rationale-input]").fill("Typed reason.");
    const decision = page.locator("article[data-cf-form='d-scope']");
    await decision.locator("[data-cf-form-action='decline']").click();
    await decision.locator("[data-cf-decline-reason]").fill("Typed decline.");
    await saveNote(page, "A note beside the answers.");
    const check = async (where) => {
      const kept = await page.evaluate(() => JSON.stringify(Object.entries(sessionStorage)));
      if (!kept.includes("A note beside the answers.")) throw new Error(`${where}: the tab's copy lost the note`);
      for (const text of ["typed@example.org", "Typed reason.", "Typed decline."]) {
        if (kept.includes(text)) throw new Error(`${where}: browser storage holds "${text}"`);
      }
    };
    await check("while the save fails");
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(page);
    await openNotes(second);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await second.close();
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await page.getByTestId("other-window").waitFor({ timeout: 60_000 });
    await page.getByTestId("edit-here").click();
    await page.getByTestId("not-saved-here").filter({ hasText: "typed@example.org" }).waitFor({ timeout: 60_000 });
    await check("after Edit here");
  });

  // Before the repair the receipt of one form dropped the answer another
  // form was still sending, and its failure did not save it again.
  await runCase("an answer whose send fails after another form's receipt comes back after a reload", async () => {
    const id = open(await formsDocument());
    const page = await reviewPage();
    // The notes panel stays closed: while it is open, a press on a form pins a
    // note there, and in this window size the panel covers the form.
    const form = page.locator("article[data-cf-form='store-choice']");
    const decision = page.locator("article[data-cf-form='d-scope']");
    const kept = async () => Object.keys((await serviceDraft(id))?.forms ?? {}).map((key) => key.split(":")[0]).sort().join();
    const holdAnswer = boundedHold("the first form's answer");
    await page.route("**/app/api/answers", async (route) => {
      if (JSON.parse(route.request().postData() ?? "{}").form_id !== "store-choice") return route.continue();
      await holdAnswer.wait();
      return route.abort("connectionreset");
    });
    try {
      await form.locator("[data-cf-field='home'] input[value='local']").check();
      await form.locator("[data-cf-field='keep-days'] input").fill("45");
      await decision.locator("input[value='a']").check();
      await until(async () => await kept() === "d-scope,store-choice", 60_000, "both answers in the draft");
      await form.locator("[data-cf-form-action='submit']").click();
      await page.locator("article[data-cf-form='store-choice'][data-cf-form-state='submitting']").waitFor({ timeout: 60_000 });
      await decision.locator("[data-cf-form-action='submit']").click();
      await page.locator("article[data-cf-form='d-scope'][data-cf-form-state='stored']").waitFor({ timeout: 60_000 });
      await until(async () => !(await kept()).includes("d-scope"), 60_000, "the stored answer to leave the draft");
      if (await kept() !== "store-choice") throw new Error("the draft lost the answer on its way");
    } finally {
      holdAnswer.release();
    }
    await page.locator("article[data-cf-form='store-choice'][data-cf-form-state='failed']").waitFor({ timeout: 60_000 });
    holdAnswer.assertNotExpired();
    // Longer than the pause before a save.
    await delay(1_000);
    if (await kept() !== "store-choice") throw new Error("the draft lost the answer whose send failed");
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await until(async () => await form.locator("[data-cf-field='keep-days'] input").inputValue() === "45", 60_000, "the failed answer to come back");
  });

  // Before the repair the draft that loaded late replaced what the reviewer
  // had typed in a form meanwhile.
  await runCase("a form answer typed while the draft loads stays", async () => {
    const id = open(await formsDocument());
    const page = await reviewPage();
    await openNotes(page);
    const field = (name) => page.locator(`article[data-cf-form='store-choice'] [data-cf-field='${name}'] input`);
    await field("keep-days").fill("45");
    await field("contact").fill("saved@example.org");
    await waitSaved(page);
    const holdLoad = boundedHold("the draft load");
    await page.route("**/app/api/draft/load", async (route) => {
      await holdLoad.wait();
      await route.continue();
    });
    try {
      await page.reload({ waitUntil: "domcontentloaded", timeout: EVENT_TIMEOUT_MS });
      await page.locator("article[data-cf-form='store-choice'][data-cf-form-state='editing']").waitFor({ timeout: 60_000 });
      await field("keep-days").fill("60");
    } finally {
      holdLoad.release();
    }
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await until(async () => await field("contact").inputValue() === "saved@example.org", 60_000, "the saved entry beside it");
    if (await field("keep-days").inputValue() !== "60") throw new Error("the older saved answer replaced the typed one");
    await openNotes(page);
    await waitSaved(page);
    const kept = Object.values((await serviceDraft(id))?.forms ?? {})[0]?.values;
    if (kept?.["keep-days"] !== 60 || kept?.contact !== "saved@example.org") throw new Error(`the draft does not hold both entries: ${JSON.stringify(kept)}`);
  });

  await runCase("a form answer whose save failed comes back after a reload", async () => {
    open(await formsDocument());
    const page = await reviewPage();
    await page.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    const field = page.locator("article[data-cf-form='store-choice'] [data-cf-field='keep-days'] input");
    await field.fill("45");
    await openNotes(page);
    await page.getByTestId("draft-save-state").filter({ hasText: "Your draft is not saved yet." }).waitFor({ timeout: 60_000 });
    await page.unroute("**/app/api/draft/save");
    page.on("dialog", (dialog) => void dialog.accept());
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await until(async () => await field.inputValue() === "45", 60_000, "the form answer to come back");
  });

  // R2: before the repair one failed load at the start turned saving off
  // for the life of the page, and said nothing.
  await runCase("a failed first load is tried again, and the page says what is not saved", async () => {
    const id = open(document);
    const page = await reviewPage();
    let refused = 0;
    await page.route("**/app/api/draft/load", async (route) => {
      if (refused++ === 0) await route.fulfill({ status: 503, contentType: "text/plain", body: "busy" });
      else await route.continue();
    });
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    await page.getByTestId("draft-save-state").filter({ hasText: "Pictures and form answers are not saved yet." }).waitFor({ timeout: 60_000 });
    await saveNote(page, "Written while the load failed.");
    await page.getByTestId("draft-save-state").filter({ hasText: "Draft notes are sent only when you submit this review." }).waitFor({ timeout: 60_000 });
    await waitSaved(page);
    const kept = await serviceDraft(id);
    if (!kept?.notes?.some((note) => note.body === "Written while the load failed.")) throw new Error(`the note never reached the service: ${JSON.stringify(kept)}`);
  });

  // a254 (1a): before the repair flushOnHide sent no goodbye while a save was
  // in flight and nothing else was queued, leaving the reloaded page read-only.
  await runCase("reload while a save is held stays editable and keeps the note", async () => {
    const id = open(document);
    const page = await reviewPage();
    await saveNote(page, "Saved before.");
    await waitSaved(page);
    let heldSeen = false;
    const holdSave = boundedHold("the first draft save");
    let heldOnce = false;
    await page.route("**/app/api/draft/save", async (route) => {
      const body = JSON.parse(route.request().postData() ?? "{}");
      if (!body.goodbye && !heldOnce) {
        heldOnce = true;
        heldSeen = true;
        await holdSave.wait();
        await route.abort().catch(() => {});
        return;
      }
      await route.continue();
    });
    try {
      await saveNote(page, "Held in flight.");
      await until(() => heldSeen, EVENT_TIMEOUT_MS, "the first draft save to be held in flight");
      await page.reload({ timeout: EVENT_TIMEOUT_MS });
    } finally {
      holdSave.release();
    }
    await page.unroute("**/app/api/draft/save");
    holdSave.assertNotExpired();
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    if (await page.getByTestId("other-window").count()) throw new Error("the reloaded page turned read-only while a save was held");
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    for (const body of ["Saved before.", "Held in flight."]) {
      if (!bodies.includes(body)) throw new Error(`the draft lost "${body}": ${JSON.stringify(bodies)}`);
    }
    await saveNote(page, "Written after reload.");
    await waitSaved(page);
  });

  // a254 (1b): before the repair a claim that completed on the service after
  // the browser aborted left a server-only writer id, locking out the page.
  await runCase("a claim that completes after the page gave up still lets that page write", async () => {
    const id = open(document);
    const page = await reviewPage();
    let abortedOnce = false;
    let retryClaimSeen = false;
    await page.route("**/app/api/draft/claim", async (route) => {
      if (!abortedOnce) {
        abortedOnce = true;
        await route.fetch();
        await route.abort();
        return;
      }
      await route.continue();
      retryClaimSeen = true;
    });
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    // Bound the retry wait to 15 s (well below the 90 s writer lease) so a
    // foreign-writer lockout fails instead of recovering after lease expiry.
    await until(() => retryClaimSeen, 60_000, "the page to retry claiming its own writer");
    await page.getByTestId("draft-save-state").filter({ hasText: "Draft notes are sent only when you submit this review." }).waitFor({ timeout: 60_000 });
    if (await page.getByTestId("other-window").count()) throw new Error("the page turned read-only after reclaiming its own writer");
    if (await page.getByTestId("tool-whole-doc").isDisabled()) throw new Error("the page is not editable after reclaiming its own writer");
    const savedResponse = page.waitForResponse(
      (response) => response.url().includes("/app/api/draft/save") && response.status() === 200,
      { timeout: 60_000 },
    );
    await saveNote(page, "Written after aborted claim.");
    await savedResponse;
    await page.getByTestId("draft-save-state").and(page.locator("[data-state='saved']")).waitFor({ timeout: 60_000 });
    const kept = await serviceDraft(id);
    if (!kept?.notes?.some((note) => note.body === "Written after aborted claim.")) {
      throw new Error(`the note did not reach the draft: ${JSON.stringify(kept)}`);
    }
  });

  // a254 (2): before the repair typing B while A was in flight caused goodbye B
  // to send A's base_version and get a 409 once A landed first, losing B.
  await runCase("close with A in flight and B typed keeps B when A lands first", async () => {
    const id = open(document);
    const page = await reviewPage();
    let aLanded = false;
    const holdA = boundedHold("edit A save");
    let heldOnce = false;
    await page.route("**/app/api/draft/save", async (route) => {
      const body = JSON.parse(route.request().postData() ?? "{}");
      if (!body.goodbye && !heldOnce) {
        heldOnce = true;
        await route.fetch();
        aLanded = true;
        await holdA.wait();
        await route.abort().catch(() => {});
        return;
      }
      await route.continue();
    });
    try {
      await saveNote(page, "Edit A.");
      await until(() => aLanded, EVENT_TIMEOUT_MS, "edit A save to reach the service");
      await saveNote(page, "Edit B.");
      await page.reload({ timeout: EVENT_TIMEOUT_MS });
    } finally {
      holdA.release();
    }
    await page.unroute("**/app/api/draft/save");
    holdA.assertNotExpired();
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    if (await page.getByTestId("other-window").count()) throw new Error("the reloaded page turned read-only after goodbye");
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    for (const body of ["Edit A.", "Edit B."]) {
      if (!bodies.includes(body)) throw new Error(`the draft lost "${body}": ${JSON.stringify(bodies)}`);
    }
  });

  // a260 (1): before the repair a reload after a goodbye that saved the exact
  // same content saw a newer version than sessionStorage's unsavedSince and
  // marked its own copy stale, turning read-only and stopping retries.
  await runCase("reload after a goodbye with the same content is editable", async () => {
    const id = open(document);
    const page = await reviewPage();
    await saveNote(page, "Saved by goodbye.");
    // Reload immediately before the 300 ms debounce flush so sessionStorage
    // still carries unsavedSince while pagehide's goodbye raises the version.
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(page);
    if (await page.getByTestId("other-window").count()) throw new Error("the reloaded page marked its own goodbye draft stale");
    if (await page.getByTestId("tool-whole-doc").isDisabled()) throw new Error("the reloaded page is not editable");
    const rows = await page.getByTestId("note-row").allInnerTexts();
    if (!rows.some((row) => row.includes("Saved by goodbye."))) throw new Error(`the note is gone: ${JSON.stringify(rows)}`);
    await saveNote(page, "Edited after goodbye reload.");
    await waitSaved(page);
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    for (const body of ["Saved by goodbye.", "Edited after goodbye reload."]) {
      if (!bodies.includes(body)) throw new Error(`the draft lost "${body}": ${JSON.stringify(bodies)}`);
    }
  });

  // a260 (2): before the repair the read-only retry treated words that the
  // second window only displayed as typed there, restoring a submitted draft.
  await runCase("second window displayed, first submits, retry leaves the draft empty and sends no save", async () => {
    const id = open(document);
    const first = await reviewPage();
    await saveNote(first, "Only displayed in second.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openLookingNotes(second);
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    const secondSaves = [];
    second.on("request", (req) => {
      if (req.url().endsWith("/app/api/draft/save")) secondSaves.push(req.postData() ?? "");
    });
    await first.locator("#cf-review-verdict").selectOption("approve_with_notes");
    await first.getByTestId("submit-all").click();
    await first.getByTestId("review-sent").waitFor({ timeout: 60_000 });
    await first.close();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    if (await second.getByTestId("tool-whole-doc").isDisabled()) throw new Error("the second window did not become editable");
    if (await second.getByTestId("note-row").count()) throw new Error("the second window kept notes from the submitted review");
    if (secondSaves.length) throw new Error(`the second window sent unexpected draft saves: ${JSON.stringify(secondSaves)}`);
    const kept = await serviceDraft(id);
    if (kept?.notes?.length) throw new Error(`the submitted draft came back on disk: ${JSON.stringify(kept)}`);
  });

  // a260 (2): a read-only second window holding words typed in it must keep
  // them and must not overwrite the service's saved draft when the first leaves.
  await runCase("second window with own typed words keeps them and does not write over anything", async () => {
    const id = open(document);
    const first = await reviewPage();
    await saveNote(first, "Saved by first window.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    let typed = false;
    await second.route("**/app/api/draft/load", async (route) => {
      if (!typed) await route.fulfill({ status: 503, contentType: "text/plain", body: "busy" });
      else await route.continue();
    });
    await second.reload({ timeout: EVENT_TIMEOUT_MS });
    await second.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(second);
    await saveNote(second, "Typed in second window.");
    typed = true;
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    await first.close();
    // Wait for one read-only retry probe after the first window closed.
    await second.waitForResponse((response) => response.url().endsWith("/app/api/draft/load") && response.status() === 200, { timeout: 60_000 });
    const rows = await second.getByTestId("note-row").allInnerTexts();
    if (!rows.some((row) => row.includes("Typed in second window."))) throw new Error(`the second window lost its typed words: ${JSON.stringify(rows)}`);
    if (!await second.getByTestId("other-window").isVisible()) throw new Error("the second window dropped read-only over a diverging draft");
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    if (bodies.join("|") !== "Saved by first window.") throw new Error(`the saved draft was overwritten: ${JSON.stringify(bodies)}`);
  });

  // Delayed goodbye: A lands while its reply is held, edit B is made, reload
  // finishes initial load into provisional staleCopy before goodbye lands,
  // then goodbye stores A+B and releases; the reloaded page reconciles on its
  // own without clicking Edit here.
  await runCase("reload reconciles automatically after a delayed goodbye lands with matching content", async () => {
    const id = open(document);
    const page = await reviewPage();
    let aLanded = false;
    const holdA = boundedHold("edit A save");
    let heldA = false;
    await page.route("**/app/api/draft/save", async (route) => {
      const postData = route.request().postData() ?? "{}";
      const body = JSON.parse(postData);
      if (!body.goodbye && !heldA) {
        heldA = true;
        await route.fetch();
        aLanded = true;
        await holdA.wait();
        await route.abort().catch(() => {});
        return;
      }
      await route.continue();
    });
    try {
      await saveNote(page, "Delayed goodbye edit A.");
      await until(() => aLanded, EVENT_TIMEOUT_MS, "edit A save to reach the service");
      await saveNote(page, "Delayed goodbye edit B.");
      // Capture and hold the old page's pagehide keepalive goodbye at
      // window.fetch before reload: Chromium's browser-process keepalive loader
      // can bypass page.route or detach route.request().allHeaders() on unload.
      // Replaying the captured POST below tests delayed arrival and automatic
      // staleCopy reconciliation, not the browser's own late unload delivery;
      // the case "close with A in flight and B typed keeps B when A lands first"
      // exercises real browser keepalive delivery on reload with A outstanding.
      await page.evaluate(() => {
        sessionStorage.removeItem("__cf_test_delayed_goodbye");
        const realFetch = window.fetch.bind(window);
        window.fetch = (input, init) => {
          const url = typeof input === "string"
            ? input
            : input instanceof URL
              ? input.href
              : input.url;
          const raw = typeof init?.body === "string" ? init.body : "";
          let parsed = null;
          try { parsed = raw ? JSON.parse(raw) : null; } catch { /* not JSON */ }
          if (url.endsWith("/app/api/draft/save") && parsed?.goodbye === true) {
            const headers = init?.headers instanceof Headers
              ? Object.fromEntries(init.headers.entries())
              : (init?.headers ?? {});
            sessionStorage.setItem("__cf_test_delayed_goodbye", JSON.stringify({
              url: new URL(url, window.location.href).href,
              headers,
              body: raw,
              keepalive: Boolean(init?.keepalive),
            }));
            return new Promise((resolvePromise) => {
              setTimeout(() => resolvePromise(new Response(null, { status: 204 })), 30_000);
            });
          }
          return realFetch(input, init);
        };
      });
      await page.reload({ timeout: EVENT_TIMEOUT_MS });
    } finally {
      holdA.release();
    }
    await page.unroute("**/app/api/draft/save");
    holdA.assertNotExpired();
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    const delayedGoodbye = await page.evaluate(() => {
      const stored = sessionStorage.getItem("__cf_test_delayed_goodbye");
      sessionStorage.removeItem("__cf_test_delayed_goodbye");
      return stored ? JSON.parse(stored) : null;
    });
    if (!delayedGoodbye || !delayedGoodbye.keepalive) {
      throw new Error(`pagehide did not send a keepalive goodbye save before reload: ${JSON.stringify(delayedGoodbye)}`);
    }
    const goodbyePayload = JSON.parse(delayedGoodbye.body);
    const goodbyeBodies = (goodbyePayload?.draft?.notes ?? []).map((note) => note.body);
    if (
      goodbyePayload?.goodbye !== true
      || goodbyeBodies.length !== 2
      || goodbyeBodies[0] !== "Delayed goodbye edit A."
      || goodbyeBodies[1] !== "Delayed goodbye edit B."
    ) {
      throw new Error(`captured goodbye did not hold exactly A and B: ${JSON.stringify(goodbyeBodies)}`);
    }
    await openNotes(page);
    await page.getByTestId("other-window").filter({ hasText: STALE_COPY_TEXT }).waitFor({ timeout: 60_000 });
    const replay = await page.evaluate(async (savedGoodbye) => {
      const response = await fetch(savedGoodbye.url, {
        method: "POST",
        credentials: "same-origin",
        headers: savedGoodbye.headers,
        body: savedGoodbye.body,
        signal: AbortSignal.timeout(15_000),
      });
      return { ok: response.ok, status: response.status, text: await response.text() };
    }, delayedGoodbye);
    if (!replay.ok) {
      throw new Error(`delayed goodbye replay failed with status ${replay.status}: ${replay.text}`);
    }
    await page.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    if (await page.getByTestId("tool-whole-doc").isDisabled()) throw new Error("the reloaded page stayed read-only after delayed goodbye");
    const rows = await page.getByTestId("note-row").allInnerTexts();
    for (const body of ["Delayed goodbye edit A.", "Delayed goodbye edit B."]) {
      if (!rows.some((row) => row.includes(body))) throw new Error(`the reconciled page lost "${body}": ${JSON.stringify(rows)}`);
    }
    await saveNote(page, "Edit C after auto-reconcile.");
    await waitSaved(page);
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    for (const body of ["Delayed goodbye edit A.", "Delayed goodbye edit B.", "Edit C after auto-reconcile."]) {
      if (!bodies.includes(body)) throw new Error(`the draft lost "${body}": ${JSON.stringify(bodies)}`);
    }
  });

  // Full-content reconciliation (1): a locally removed note with Undo state
  // must not be overwritten when another writer leaves with the note still saved.
  await runCase("read-only recovery preserves a local note removal and Undo state", async () => {
    const id = open(document);
    const first = await reviewPage();
    await saveNote(first, "Note to remove locally.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    // Hold first's save of the removal so second takes over before it lands.
    let removalSaveArrived = false;
    const holdRemovalSave = boundedHold("the note removal save");
    let heldRemoval = false;
    await first.route("**/app/api/draft/save", async (route) => {
      if (!heldRemoval) {
        heldRemoval = true;
        removalSaveArrived = true;
        await holdRemovalSave.wait();
        await route.continue().catch(() => {});
        return;
      }
      await route.continue();
    });
    try {
      await first.getByTestId("note-remove").click();
      await until(() => removalSaveArrived, EVENT_TIMEOUT_MS, "the note removal save to arrive");
      await openNotes(second);
      await second.getByTestId("edit-here").click();
      await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    } finally {
      holdRemovalSave.release();
    }
    await first.unroute("**/app/api/draft/save");
    holdRemovalSave.assertNotExpired();
    await first.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    await second.close();
    await first.waitForResponse((response) => response.url().endsWith("/app/api/draft/load") && response.status() === 200, { timeout: 60_000 });
    if (!await first.getByTestId("other-window").isVisible()) throw new Error("read-only recovery overwrote a local note removal");
    if (await first.getByTestId("note-row").count()) throw new Error("the locally removed note came back over Undo state");
    if (!await first.getByTestId("undo-bar").isVisible()) throw new Error("the Undo bar was lost");
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    if (bodies.join("|") !== "Note to remove locally.") throw new Error(`the saved draft changed unexpectedly: ${JSON.stringify(bodies)}`);
  });

  // Counter-case for restored-editor expansion: with no open editor and no
  // saved notes, the notes panel stays closed on both first and second windows.
  await runCase("a review with no open editor and no notes keeps the notes panel closed", async () => {
    const id = open(document);
    const first = await reviewPage();
    await delay(300);
    if ((await first.getByTestId("notes-dock").getAttribute("data-open")) !== "false") {
      throw new Error("notes panel opened unexpectedly with no open editor and no notes");
    }
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await delay(300);
    if ((await second.getByTestId("notes-dock").getAttribute("data-open")) !== "false") {
      throw new Error("second read-only window opened the notes panel with no open editor and no notes");
    }
    await second.close();
  });

  // Delayed retry load: when the first load fails and a retry brings back an
  // open editor in a read-only window (small layout, 800x600), Comment mode
  // and the expanded notes panel open with Edit here clickable above no cover.
  await runCase("a delayed first load restores an open editor with the notes panel expanded", async () => {
    const id = open(document);
    const first = await reviewPage();
    await openNotes(first);
    await first.getByTestId("tool-whole-doc").click();
    await first.getByTestId("composer-text").fill("Editor from delayed load.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    let refused = 0;
    await second.route("**/app/api/draft/load", async (route) => {
      if (refused++ === 0) await route.fulfill({ status: 503, contentType: "text/plain", body: "busy" });
      else await route.continue();
    });
    await second.evaluate(() => sessionStorage.clear());
    await second.reload({ timeout: EVENT_TIMEOUT_MS });
    await second.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await second.locator("#cf-feedback-panel[data-open='true'][data-expanded='true']").waitFor({ timeout: 60_000 });
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    if ((await second.getByTestId("composer-text").inputValue()) !== "Editor from delayed load.") {
      throw new Error("delayed load did not restore the open editor text");
    }
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    if (await second.getByTestId("composer-save").isDisabled()) throw new Error("window cannot write after Edit here on delayed load");
    if ((await second.getByTestId("composer-text").inputValue()) !== "Editor from delayed load.") {
      throw new Error("Edit here lost the open editor text after delayed load");
    }
    await second.getByTestId("composer-text").fill("Editor from delayed load, continued.");
    await waitSaved(second);
    if ((await serviceDraft(id))?.editor?.body !== "Editor from delayed load, continued.") {
      throw new Error("continued editor text did not save after Edit here on delayed load");
    }
    await second.unroute("**/app/api/draft/load");
    await second.close();
  });

  // Keyboard shortcuts in a read-only editor must not bypass disabled controls,
  // and pressing Edit here afterwards in small layout unlocks writing with text kept.
  await runCase("Ctrl or Meta plus Enter does not save a read-only editor", async () => {
    const id = open(document);
    const first = await reviewPage();
    await openNotes(first);
    await first.getByTestId("tool-whole-doc").click();
    await first.getByTestId("composer-text").fill("Read-only shortcut check.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await second.locator("#cf-feedback-panel[data-open='true'][data-expanded='true']").waitFor({ timeout: 60_000 });
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    if (!await second.getByTestId("composer-save").isDisabled()) throw new Error("Save note is not disabled in a read-only editor");
    if (!await second.getByTestId("composer-cancel").isDisabled()) throw new Error("Cancel is not disabled in a read-only editor");
    await second.getByTestId("composer-text").focus();
    if (!(await second.evaluate(() => document.activeElement?.getAttribute("data-testid") === "composer-text"))) {
      throw new Error("read-only composer-text did not take focus");
    }
    await second.keyboard.press("Control+Enter");
    await second.keyboard.press("Meta+Enter");
    await second.keyboard.press("Escape");
    await delay(400);
    if (!await second.getByTestId("composer").isVisible()) throw new Error("shortcut closed the read-only editor");
    if ((await second.getByTestId("composer-text").inputValue()) !== "Read-only shortcut check.") {
      throw new Error("shortcut changed the read-only editor text");
    }
    if (await second.getByTestId("note-row").count()) throw new Error("shortcut saved a note from a read-only editor");
    const kept = await serviceDraft(id);
    if (kept?.notes?.length) throw new Error(`shortcut mutated service draft notes: ${JSON.stringify(kept.notes)}`);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    if (await second.getByTestId("composer-save").isDisabled()) throw new Error("window cannot write after Edit here");
    if ((await second.getByTestId("composer-text").inputValue()) !== "Read-only shortcut check.") {
      throw new Error("Edit here lost the editor text after shortcut check");
    }
    await second.getByTestId("composer-text").fill("Read-only shortcut check, edited.");
    await waitSaved(second);
    if ((await serviceDraft(id))?.editor?.body !== "Read-only shortcut check, edited.") {
      throw new Error("edited text did not save after Edit here");
    }
    await second.close();
  });

  // Large layout (>= 880px): a read-only restored open editor stays left of the
  // right-side notes rail so Edit here can be pressed and writing resumes with text kept.
  await runCase("a read-only restored open editor lets Edit here be pressed in the large layout", async () => {
    const id = open(document);
    const first = await reviewPage();
    await first.setViewportSize({ width: 1280, height: 800 });
    await openNotes(first);
    await first.getByTestId("tool-whole-doc").click();
    await first.getByTestId("composer-text").fill("Large layout open editor.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await second.setViewportSize({ width: 1280, height: 800 });
    await second.reload({ timeout: EVENT_TIMEOUT_MS });
    await second.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await second.locator("#cf-feedback-panel[data-open='true']").waitFor({ timeout: 60_000 });
    await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    if (await second.getByTestId("composer-save").isDisabled()) throw new Error("large layout window cannot write after Edit here");
    if ((await second.getByTestId("composer-text").inputValue()) !== "Large layout open editor.") {
      throw new Error("large layout Edit here lost the open editor text");
    }
    await second.getByTestId("composer-text").fill("Large layout open editor, edited.");
    await waitSaved(second);
    if ((await serviceDraft(id))?.editor?.body !== "Large layout open editor, edited.") {
      throw new Error("large layout edited text did not save after Edit here");
    }
    await second.close();
  });

  // Shrinking the window with an open editor on a low target must keep the
  // entire action row inside the viewport and leave the typed text unchanged.
  await runCase("resizing keeps an open editor inside the window with its text unchanged", async () => {
    const tallDoc = join(project, "tall-resize.json");
    const blocks = Array.from({ length: 18 }, (_, i) => ({
      type: "narrative",
      id: `para-${i + 1}`,
      markdown: `Paragraph ${i + 1}: enough prose to push the lower target near the foot of a 1280x800 viewport.`,
    }));
    await writeFile(tallDoc, `${JSON.stringify({ schema_version: 1, title: "Resize check", language: "en", blocks }, null, 2)}\n`);
    open(tallDoc);
    const page = await reviewPage();
    await page.setViewportSize({ width: 1280, height: 800 });
    await openNotes(page);
    const target = page.locator("[data-cf-block-id='para-18']");
    await target.evaluate((el) => el.scrollIntoView({ block: "end", inline: "nearest" }));
    const targetBox = await target.boundingBox();
    if (!targetBox || targetBox.y < 600) {
      throw new Error(`lower target was not far down at 1280x800: ${JSON.stringify(targetBox)}`);
    }
    await page.mouse.click(targetBox.x + 12, targetBox.y + targetBox.height / 2);
    await page.getByTestId("float-comment").click();
    await page.getByTestId("composer-text").fill("Kept in view on resize.");
    for (const [width, height] of [[800, 600], [1280, 500]]) {
      await page.setViewportSize({ width, height });
      await delay(150);
      const row = await page.locator("[data-testid='composer'] .row").boundingBox();
      if (!row || row.x < 0 || row.y < 0 || row.x + row.width > width || row.y + row.height > height) {
        throw new Error(`composer action row stood outside ${width}x${height}: ${JSON.stringify(row)}`);
      }
      if ((await page.getByTestId("composer-text").inputValue()) !== "Kept in view on resize.") {
        throw new Error(`composer text changed after resize to ${width}x${height}`);
      }
    }
  });

  // Full-content reconciliation (2): an open editor matching saved.editor must
  // reconcile cleanly without false divergence when the other writer leaves.
  await runCase("read-only recovery reconciles an open editor that matches saved.editor", async () => {
    const id = open(document);
    const first = await reviewPage();
    await openNotes(first);
    await first.getByTestId("tool-whole-doc").click();
    await first.getByTestId("composer-text").fill("Still typing this note.");
    await waitSaved(first);
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    // Mark first locally dirty while keeping its open editor text identical to
    // saved.editor, then let second take over and leave.
    let dirtySaveArrived = false;
    const holdDirtySave = boundedHold("the matching open-editor save");
    let heldDirty = false;
    await first.route("**/app/api/draft/save", async (route) => {
      if (!heldDirty) {
        heldDirty = true;
        dirtySaveArrived = true;
        await holdDirtySave.wait();
        await route.continue().catch(() => {});
        return;
      }
      await route.continue();
    });
    try {
      await first.getByTestId("composer-text").fill("Still typing this note.x");
      await first.getByTestId("composer-text").fill("Still typing this note.");
      await until(() => dirtySaveArrived, EVENT_TIMEOUT_MS, "the matching open-editor save to arrive");
      // Restoring an open editor opens the notes panel expanded even with zero
      // saved notes, so Edit here is visible in compact layout without expanding.
      await second.locator("#cf-feedback-panel[data-open='true'][data-expanded='true']").waitFor({ timeout: 60_000 });
      await second.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
      await second.getByTestId("edit-here").click();
      await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    } finally {
      holdDirtySave.release();
    }
    await first.unroute("**/app/api/draft/save");
    holdDirtySave.assertNotExpired();
    await first.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    // Edit here on an already-saved open editor must not copy it into notSaved,
    // so the stored draft still matches first's open editor.
    await delay(600);
    if (await second.getByTestId("not-saved-here").count()) {
      throw new Error("Edit here copied an already-saved open editor into not-saved-here");
    }
    const storedAfterTakeover = await serviceDraft(id);
    if (storedAfterTakeover?.notSaved) {
      throw new Error(`Edit here wrote spurious notSaved for a saved editor: ${JSON.stringify(storedAfterTakeover.notSaved)}`);
    }
    if (storedAfterTakeover?.editor?.body !== "Still typing this note.") {
      throw new Error(`stored editor drifted after Edit here: ${JSON.stringify(storedAfterTakeover?.editor)}`);
    }
    await second.close();
    await first.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    if (await first.getByTestId("tool-whole-doc").isDisabled()) throw new Error("first stayed read-only over an identical open editor");
    if (await first.getByTestId("composer-text").inputValue() !== "Still typing this note.") {
      throw new Error("the open editor text changed during reconciliation");
    }
    if (await first.getByTestId("not-saved-here").count()) {
      throw new Error("reconciliation added a spurious not-saved-here block");
    }

    // A differing local open editor still goes into notSaved on Edit here.
    run(codeflow, ["present", "show", id]);
    const third = await reviewPage(first);
    let diffSaveArrived = false;
    const holdDiffSave = boundedHold("the differing open-editor save");
    let heldDiff = false;
    await first.route("**/app/api/draft/save", async (route) => {
      if (!heldDiff) {
        heldDiff = true;
        diffSaveArrived = true;
        await holdDiffSave.wait();
        await route.continue().catch(() => {});
        return;
      }
      await route.continue();
    });
    try {
      await first.getByTestId("composer-text").fill("Different unsaved editor words.");
      await until(() => diffSaveArrived, EVENT_TIMEOUT_MS, "the differing open-editor save to arrive");
      await third.locator("#cf-feedback-panel[data-open='true'][data-expanded='true']").waitFor({ timeout: 60_000 });
      await third.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
      await third.getByTestId("edit-here").click();
      await third.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    } finally {
      holdDiffSave.release();
    }
    await first.unroute("**/app/api/draft/save");
    holdDiffSave.assertNotExpired();
    await first.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ timeout: 60_000 });
    await first.getByTestId("edit-here").click();
    await first.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await first.getByTestId("not-saved-here").filter({ hasText: "Note being written: Different unsaved editor words." }).waitFor({ timeout: 60_000 });
    if (await first.getByTestId("composer-text").inputValue() !== "Still typing this note.") {
      throw new Error("Edit here did not restore the saved open editor");
    }
    await third.close();
  });

  // P1: before the repair a first load that never answered kept the
  // review panel from starting at all.
  await runCase("a first load that hangs gives up after 5 seconds and the page starts", async () => {
    open(document);
    const page = await reviewPage();
    let held = 0;
    await page.route("**/app/api/draft/load", async (route) => {
      if (held++ === 0) return; // never answered
      await route.continue();
    });
    const started = Date.now();
    await page.reload({ waitUntil: "domcontentloaded", timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: 60_000 });
    if (Date.now() - started > 12_000) throw new Error("the page took too long to start");
    await openNotes(page);
    await page.getByTestId("draft-save-state").filter({ hasText: "Pictures and form answers are not saved yet." }).waitFor({ timeout: 60_000 });
  });

  // A reload of a window whose save failed, after another window saved:
  // the words it never saved stay on screen, read-only, and nothing of
  // either window is merged.
  await runCase("a reload shows unsaved words read-only after another window saved", async () => {
    const id = open(document);
    const first = await reviewPage();
    await first.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(first, "Not saved by the first window.");
    await first.getByTestId("draft-save-state").filter({ hasText: "Your draft is not saved yet." }).waitFor({ timeout: 60_000 });
    run(codeflow, ["present", "show", id]);
    const second = await reviewPage(first);
    await openLookingNotes(second);
    await second.getByTestId("edit-here").click();
    await second.getByTestId("other-window").waitFor({ state: "detached", timeout: 60_000 });
    await saveNote(second, "Saved by the second window.");
    await waitSaved(second);
    await first.unroute("**/app/api/draft/save");
    await first.reload({ timeout: EVENT_TIMEOUT_MS });
    await first.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    await openNotes(first);
    await first.getByTestId("other-window").filter({ hasText: STALE_COPY_TEXT }).waitFor({ timeout: 60_000 });
    const rows = await first.getByTestId("note-row").allInnerTexts();
    if (!rows.some((row) => row.includes("Not saved by the first window."))) throw new Error(`the reload lost the unsaved words: ${JSON.stringify(rows)}`);
    await delay(1_000);
    const bodies = ((await serviceDraft(id))?.notes ?? []).map((note) => note.body);
    if (bodies.join("|") !== "Saved by the second window.") throw new Error(`the saved draft changed: ${JSON.stringify(bodies)}`);
  });

  // R6: before the repair End review did not see a form answer that was
  // still on its way, and ended without naming it.
  await runCase("End review waits for a form answer on its way, then names it", async () => {
    open(await formsDocument());
    const page = await reviewPage();
    await page.route("**/app/api/answers", () => { /* held: no receipt arrives */ });
    const form = page.locator("article[data-cf-form='store-choice']");
    await form.locator("[data-cf-field='home'] input[value='local']").check();
    await form.locator("[data-cf-field='keep-days'] input").fill("30");
    await form.locator("[data-cf-field='channels'] input[value='rail']").check();
    await form.locator("[data-cf-field='contact'] input").fill("reviewer@example.org");
    await form.locator("button[data-cf-form-action='submit']").click();
    const asked = [];
    page.on("dialog", (dialog) => { asked.push(dialog.message()); void dialog.dismiss(); });
    await page.getByTestId("end-review").click();
    const deadline = Date.now() + 60_000;
    while (!asked.length && Date.now() < deadline) await delay(250);
    const title = (await form.locator(".cf-form__title").innerText()).trim();
    if (!asked[0]?.includes(`Your answer to "${title}" has no receipt yet. Ending may lose it.`)) throw new Error(`End review did not name the answer on its way: ${JSON.stringify(asked)}`);
  });

  // R7: before the repair End review did not name an answer kept for a
  // question that changed, and ending dropped it without a word.
  await runCase("End review names an answer to a question that changed", async () => {
    open(await formsDocument());
    const page = await reviewPage();
    // One writer: `/app/api/draft/save` rightly requires a claimed writer id,
    // and releasing it lets the reloaded page write at once.
    await page.evaluate(async () => {
      const call = (path, body) => fetch(path, { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json", "X-CF-Present": "1" }, body: JSON.stringify(body) });
      const { version, writer } = await (await call("/app/api/draft/claim", { force: true })).json();
      const saved = await call("/app/api/draft/save", { writer, base_version: version, draft: { revision: 1, notes: [], verdict: "", instruction: "", forms: {
        "store-choice:an-older-question": { values: { "keep-days": 7 }, rationales: {}, reason: "", declining: false, label: "An older question", lines: ["Days to keep: 7"] },
      } } });
      if (!saved.ok) throw new Error(`the planted draft was not saved: ${saved.status}`);
      await call("/app/api/draft/release", { writer });
    });
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    const asked = [];
    page.on("dialog", (dialog) => { asked.push(dialog.message()); void dialog.dismiss(); });
    await page.getByTestId("end-review").click();
    const deadline = Date.now() + 60_000;
    while (!asked.length && Date.now() < deadline) await delay(250);
    if (!asked[0]?.includes("Your answer to \"An older question\" belongs to a question that changed and cannot be sent. Ending discards it.")) {
      throw new Error(`End review did not name the answer to the changed question: ${JSON.stringify(asked)}`);
    }
  });

  await runCase("a save that fails says so", async () => {
    open(document);
    const page = await reviewPage();
    await page.route("**/app/api/draft/save", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the draft could not be saved" }));
    await saveNote(page, "Not saved yet.");
    await page.getByTestId("draft-save-state").filter({ hasText: "Your draft is not saved yet." }).waitFor({ timeout: 60_000 });
    let asked = false;
    page.once("dialog", (dialog) => { asked = dialog.type() === "beforeunload"; void dialog.dismiss(); });
    await page.close({ runBeforeUnload: true });
    await delay(1_000);
    if (!asked) throw new Error("closing with an unsaved draft did not ask");
  });

  await runCase("the draft is private and in no log", async () => {
    const files = await find(runRoot, "draft.json");
    if (!files.length) throw new Error("no draft.json was written");
    for (const file of files) {
      const mode = (await stat(file)).mode & 0o777;
      if (mode & 0o077) throw new Error(`${file} has mode ${mode.toString(8)}`);
    }
    for (const log of [...await find(runRoot, ".log"), ...await find(runRoot, ".jsonl")]) {
      const text = await readFile(log, "utf8").catch(() => "");
      if (text.includes(NOTE) && !log.endsWith("events.jsonl")) throw new Error(`${log} holds the draft words`);
    }
  });

  // A3: before the repair a plain reload cleared a form answer that was not
  // sent, and a note's picture (the tab's copy keeps none).
  await runCase("a plain reload keeps a form answer and a note's picture", async () => {
    const forms = JSON.parse(await readFile(join(webRoot, "../tests/fixtures/contract-v2/documents/v2-forms.json"), "utf8"));
    forms.blocks.unshift({ type: "narrative", id: "picture", markdown: "A paragraph to mark with an area note, so the note has a picture." });
    const formsDocument = join(project, "forms.json");
    await writeFile(formsDocument, `${JSON.stringify(forms, null, 2)}\n`);
    open(formsDocument);
    const page = await reviewPage();
    const form = page.locator("article[data-cf-form='store-choice']");
    await form.locator("[data-cf-field='keep-days'] input").fill("30");
    await form.locator("[data-cf-field='home'] input[value='local']").check();
    // Press Comment as a reviewer does when marking a block: leave the compact
    // bottom sheet collapsed and center the target clear of the fixed bars.
    const dock = page.getByTestId("notes-dock");
    if ((await dock.getAttribute("data-open")) !== "true") {
      await page.locator("#cf-comment-toggle").click();
      await page.locator("#cf-feedback-panel[data-open='true']").waitFor({ timeout: 60_000 });
    }
    if (await page.getByTestId("notes-expand").isVisible() && (await dock.getAttribute("data-expanded")) === "true") {
      await page.getByTestId("notes-expand").click();
      await page.locator("#cf-feedback-panel[data-expanded='false']").waitFor({ timeout: 60_000 });
    }
    const block = page.locator("[data-cf-block-id='picture']");
    await block.evaluate((el) => el.scrollIntoView({ block: "center", inline: "nearest" }));
    const box = await block.boundingBox();
    if (!box) throw new Error("picture block has no bounding box");
    await page.keyboard.down("Shift");
    await page.mouse.move(box.x + 10, box.y + 4);
    await page.mouse.down();
    await page.mouse.move(box.x + Math.min(200, box.width - 6), box.y + Math.min(30, box.height - 4), { steps: 10 });
    await page.mouse.up();
    await page.keyboard.up("Shift");
    await page.getByTestId("float-comment").click();
    await page.getByTestId("composer-text").fill("A note with a picture.");
    await page.getByTestId("composer-save").click();
    await page.getByTestId("composer").waitFor({ state: "detached", timeout: 60_000 });
    await page.getByTestId("draft-save-state").and(page.locator("[data-state='saved']")).waitFor({ timeout: 60_000 });
    await delay(600);
    await page.reload({ timeout: EVENT_TIMEOUT_MS });
    await page.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: EVENT_TIMEOUT_MS });
    if (await form.locator("[data-cf-field='keep-days'] input").inputValue() !== "30") throw new Error("the reload cleared the form answer");
    if (!await form.locator("[data-cf-field='home'] input[value='local']").isChecked()) throw new Error("the reload cleared the chosen option");
    const kept = await page.evaluate(async () => {
      const response = await fetch("/app/api/draft/load", { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json", "X-CF-Present": "1" }, body: "{}" });
      return (await response.json()).draft;
    });
    const note = kept?.notes?.find((candidate) => candidate.body === "A note with a picture.");
    if (!note) throw new Error("the reload lost the note");
    if (!note.excerpt?.image?.data_base64) throw new Error("the reload lost the note's picture");
  });

  await runCase("a sent review leaves no draft", async () => {
    const id = open(document);
    let page = await reviewPage();
    await writeReview(page);
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor({ timeout: 60_000 });
    await delay(1_000);
    run(codeflow, ["present", "close", id]);
    await until(() => session(id).status === "closed", 60_000, "the session to close");
    await browser.close().catch(() => {});
    run(codeflow, ["present", "show", id]);
    if (session(id).status !== "closed") throw new Error("a review with no draft opened again");
  });
} finally {
  await browser?.close().catch(() => {});
  for (const id of sessions) {
    try { run(codeflow, ["present", "close", id]); } catch { /* already closed */ }
  }
  for (const pid of processesUnder(runRoot)) {
    try { process.kill(pid, "SIGKILL"); } catch { /* gone */ }
  }
  await rm(runRoot, { recursive: true, force: true }).catch(() => {});
}
if (failures.length) {
  console.error(`${failures.length} draft case(s) failed: ${failures.join("; ")}`);
  process.exit(1);
}

// The forms fixture with a paragraph before it, written once.
async function formsDocument() {
  const forms = JSON.parse(await readFile(join(webRoot, "../tests/fixtures/contract-v2/documents/v2-forms.json"), "utf8"));
  forms.blocks.unshift({ type: "narrative", id: "picture", markdown: "A paragraph to mark with an area note, so the note has a picture." });
  const path = join(project, "forms.json");
  await writeFile(path, `${JSON.stringify(forms, null, 2)}\n`);
  return path;
}

// Waits until the page has saved every change, after its short pause.
async function waitSaved(page) {
  await delay(600);
  await page.getByTestId("draft-save-state").and(page.locator("[data-state='saved']")).waitFor({ timeout: 60_000 });
}

// The draft the service holds for the page's session.
// The draft as the service keeps it, read from its file: loading it through
// the page would make the reading window the one that writes.
async function serviceDraft(id) {
  const file = (await find(runRoot, "draft.json")).find((path) => path.includes(id));
  if (!file) return null;
  return JSON.parse(await readFile(file, "utf8")).draft ?? null;
}

function open(document) {
  const opened = run(codeflow, ["present", "open", document]);
  const id = opened.match(/opened ([0-9a-f-]{36})/u)?.[1];
  if (!id) throw new Error(`present open did not launch: ${opened}`);
  sessions.push(id);
  caseSessions.push(id);
  return id;
}

async function writeReview(page) {
  await saveNote(page, NOTE);
  await page.locator("#cf-review-verdict").selectOption("request_changes");
  await page.locator("#cf-review-instruction").fill(SUMMARY);
  // The page saves after a short pause.
  await page.getByTestId("draft-save-state").and(page.locator("[data-state='saved']")).waitFor({ timeout: 60_000 });
  await delay(600);
}

async function expectReview(page) {
  await openNotes(page);
  const rows = await page.getByTestId("note-row").allInnerTexts();
  if (!rows.some((row) => row.includes(NOTE))) throw new Error(`the note is gone: ${JSON.stringify(rows)}`);
  if (await page.locator("#cf-review-verdict").inputValue() !== "request_changes") throw new Error("the verdict is gone");
  if (await page.locator("#cf-review-instruction").inputValue() !== SUMMARY) throw new Error("the summary is gone");
}

async function openNotes(page) {
  const dock = page.getByTestId("notes-dock");
  if ((await dock.getAttribute("data-open")) !== "true") {
    await page.locator("#cf-comment-toggle").click();
    await page.locator("#cf-feedback-panel[data-open='true']").waitFor({ timeout: 60_000 });
  }
  if (await page.getByTestId("notes-expand").isVisible() && (await dock.getAttribute("data-expanded")) !== "true") {
    await page.getByTestId("notes-expand").click();
  }
}

// Opens the notes of a window that only looks, once its draft is loaded: the
// page then holds the notice, in the closed panel. Before that the panel opens
// folded and unfolds with the load, and a press on "Show notes" at that moment
// folds it again. Callers still require the notice to be visible.
async function openLookingNotes(page) {
  await page.getByTestId("other-window").filter({ hasText: READ_ONLY_TEXT }).waitFor({ state: "attached", timeout: 60_000 });
  await openNotes(page);
}

async function saveNote(page, body) {
  await openNotes(page);
  // A kept whole-document note marker rightly includes "Whole document" in its
  // accessible name for screen-reader users, so the tool is selected by test id.
  await page.getByTestId("tool-whole-doc").click();
  await page.getByTestId("composer-text").fill(body);
  await page.getByTestId("composer-save").click();
  await page.getByTestId("composer").waitFor({ state: "detached", timeout: 60_000 });
}

function run(executable, args) {
  return execFileSync(executable, args, { cwd: project, env: env(), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 60_000 });
}

function session(id) {
  const found = JSON.parse(run(codeflow, ["present", "list"])).find((entry) => entry.id === id);
  if (!found) throw new Error(`session ${id} is not listed`);
  return found;
}

async function reviewPage(other) {
  browser ??= await connect();
  const deadline = Date.now() + 120_000;
  for (;;) {
    for (const context of browser.contexts()) {
      for (const candidate of context.pages()) {
        if (candidate !== other && /^http:\/\/127\.0\.0\.1:\d+\/app\/$/u.test(candidate.url())) {
          candidate.setDefaultTimeout(EVENT_TIMEOUT_MS);
          candidate.setDefaultNavigationTimeout(EVENT_TIMEOUT_MS);
          await candidate.locator("#cf-comment-toggle").waitFor({ state: "visible", timeout: 60_000 });
          return candidate;
        }
      }
    }
    if (Date.now() >= deadline) throw new Error("no review window appeared");
    await delay(250);
  }
}

async function connect() {
  const deadline = Date.now() + 60_000;
  for (;;) {
    try {
      return await chromium.connectOverCDP(`http://127.0.0.1:${debuggingPort}`);
    } catch (error) {
      if (Date.now() >= deadline) throw error;
      await delay(250);
    }
  }
}

async function find(root, suffix) {
  const found = [];
  for (const entry of await readdir(root, { withFileTypes: true, recursive: true }).catch(() => [])) {
    if (entry.isFile() && entry.name.endsWith(suffix)) found.push(join(entry.parentPath ?? entry.path, entry.name));
  }
  return found;
}

function processesUnder(root) {
  const listing = execFileSync("ps", ["-axo", "pid=,command="], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  return listing.split("\n")
    .filter((line) => line.includes(root))
    .map((line) => Number.parseInt(line.trim(), 10))
    .filter((pid) => Number.isInteger(pid) && pid !== process.pid);
}

async function until(check, timeout, what) {
  const deadline = Date.now() + timeout;
  while (!await check()) {
    if (Date.now() >= deadline) throw new Error(`timed out after ${timeout} ms waiting for ${what}`);
    await delay(250);
  }
}

function boundedHold(what, timeout = EVENT_TIMEOUT_MS) {
  let done = false;
  let started = false;
  let expired = false;
  let timer = null;
  let resolveHold;
  const promise = new Promise((resolvePromise) => {
    resolveHold = resolvePromise;
  });
  const release = () => {
    if (done) return;
    done = true;
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    resolveHold();
  };
  const wait = () => {
    if (!done && !started) {
      started = true;
      timer = setTimeout(() => {
        if (!done) {
          expired = true;
          done = true;
          timer = null;
          resolveHold();
        }
      }, timeout);
      timer.unref?.();
    }
    return promise;
  };
  const assertNotExpired = () => {
    if (expired) {
      throw new Error(`held ${what} expired after ${timeout} ms before the test released it`);
    }
  };
  return { wait, release, assertNotExpired };
}

async function freePort() {
  return await new Promise((resolvePromise, reject) => {
    const server = createServer();
    const timer = setTimeout(() => {
      server.close();
      reject(new Error("timed out after 5000 ms waiting for a free loopback port"));
    }, 5_000);
    timer.unref?.();
    server.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => {
        clearTimeout(timer);
        resolvePromise(port);
      });
    });
  });
}

function delay(ms) {
  return new Promise((resolvePromise) => { setTimeout(resolvePromise, ms); });
}
