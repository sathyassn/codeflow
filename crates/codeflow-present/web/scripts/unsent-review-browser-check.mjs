import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const DRAFT_KEY = "cf-present-draft:019f9b53-a341-7fa7-84c2-5f198ceea001";
const EMPTY = { verdict: "", summary: "", notes: [] };
// The service's words for a known number with other content; the page reads them.
const REFUSAL = "was reused with different content";

/**
 * What a reviewer typed is never lost: an unsent review comes back after a
 * reload, and a review never leaves without a note that is still being saved.
 * Every case runs, so one failure does not hide the next.
 */
export async function checkUnsentReview(browser, origin) {
  const failures = [];
  const run = async (name, work) => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    let page;
    try {
      page = await context.newPage();
      const errors = [];
      page.on("pageerror", (error) => errors.push(error.message));
      const sent = await openFixture(page, origin);
      await work(page, sent);
      assert.deepEqual(errors, [], "the page reported an error");
      process.stdout.write(`PASS unsent review: ${name}\n`);
    } catch (error) {
      failures.push(name);
      process.stdout.write(`FAIL unsent review: ${name}: ${error.message}\n`);
    } finally {
      // The page keeps asking for its threads, so a route handler can be
      // between its fetch and its read when the case ends. Closing disposes
      // that answer; the handler's error after this point is no finding.
      await page?.unrouteAll({ behavior: "ignoreErrors" });
      await context.close();
    }
  };

  for (const { name, entered, notice } of [
    { name: "a verdict and a summary", entered: { verdict: "request_changes", summary: "Name the owner.", notes: [] }, notice: "Restored your draft." },
    { name: "a verdict alone", entered: { verdict: "approve", summary: "", notes: [] }, notice: "Restored your draft." },
    { name: "a summary alone", entered: { verdict: "", summary: "Only a summary.", notes: [] }, notice: "Restored your draft." },
    { name: "a note, a verdict and a summary", entered: { verdict: "approve_with_notes", summary: "All three.", notes: ["A saved note."] }, notice: "Restored 1 note from your draft." },
  ]) {
    await run(`${name} come back after a reload, and not once sent or cleared`, async (page, sent) => {
      for (const body of entered.notes) await saveDocumentNote(page, body);
      if (entered.verdict) await page.locator("#cf-review-verdict").selectOption(entered.verdict);
      await page.locator("#cf-review-instruction").fill(entered.summary);
      await reload(page);
      assert.deepEqual(await shownReview(page), entered, "the reload lost part of the review");
      assert.equal(await page.getByTestId("restore-notice").locator("span").textContent(), notice);

      if (entered.verdict) {
        await page.getByTestId("submit-all").click();
        await page.getByTestId("review-sent").waitFor();
        assert.deepEqual(sent.map(({ step, body }) => [step, body.verdict, body.instruction ?? "", body.notes.map((note) => note.body)]),
          [["review", entered.verdict, entered.summary, entered.notes]]);
      } else {
        await page.locator("#cf-review-instruction").fill("");
      }
      assert.equal(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY), null, "the draft outlived the review");
      await reload(page);
      assert.deepEqual(await shownReview(page), EMPTY, "the reload brought back a review that is gone");
    });
  }

  for (const { name, button, verdict, pictureFails, steps } of [
    { name: "End review waits for the note being saved", button: "end-review", verdict: "approve_with_notes", pictureFails: false, steps: ["review", "end"] },
    { name: "End review sends the note without its picture when that fails", button: "end-review", verdict: "approve_with_notes", pictureFails: true, steps: ["review", "end"] },
    { name: "Submit review waits for the note being saved", button: "submit-all", verdict: "approve", pictureFails: false, steps: ["review"] },
  ]) {
    await run(name, async (page, sent) => {
      const questions = [];
      page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
      await page.locator("#cf-review-verdict").selectOption(verdict);
      await startAreaNote(page, "The last note.");
      await pressTwice(page, button);
      // The other button is no way around the wait either.
      await pressTwice(page, button === "end-review" ? "submit-all" : "end-review");
      const early = { questions: questions.length, sent: sent.length };
      if (pictureFails) await page.evaluate(() => { HTMLCanvasElement.prototype.getContext = () => { throw new Error("no canvas"); }; });
      await page.evaluate(() => window.__gates.blob.release());
      if (steps.includes("end")) await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
      else await page.getByTestId("review-sent").waitFor();

      const reviews = sent.filter(({ step }) => step === "review").map(({ body }) => body);
      assert.deepEqual(
        { steps: sent.map(({ step }) => step), notes: reviews.map((review) => review.notes.map((note) => note.body)) },
        { steps, notes: [["The last note."]] },
        "the review left without the note, or was sent twice",
      );
      assert.deepEqual(early, { questions: 0, sent: 0 }, "the page went on before the note was saved");
      assert.equal(Boolean(reviews[0].notes[0].excerpt?.image), !pictureFails, "the note's picture");
      assert.deepEqual(questions, button === "end-review" ? ["End this review? Your 1 draft note and your verdict, Approve with notes, are sent first, then this window closes."] : []);
      assert.equal(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY), null, "the draft outlived the review");
    });
  }

  // A chosen verdict is part of the review like a note: End review sends it,
  // and ends the session only once the service has it.
  await run("End review sends a chosen verdict that has no note, and ends only once the service has it", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    // The answer to the review waits until the case releases it.
    let release;
    const released = new Promise((done) => { release = done; });
    let posted;
    const reached = new Promise((done) => { posted = () => done("review"); });
    let endedFirst;
    const ended = new Promise((done) => { endedFirst = () => done("end"); });
    await page.route("**/app/api/reviews", async (route) => {
      sent.push({ step: "review", body: route.request().postDataJSON() });
      posted();
      await released;
      await route.fulfill({ status: 200, contentType: "application/json", body: '{"event_id":"evt-unsent-review","state":"received"}' });
    });
    await page.route("**/app/api/session/end", async (route) => {
      sent.push({ step: "end" });
      endedFirst();
      await route.fulfill({ status: 200, contentType: "application/json", body: '{"state":"closed"}' });
    });
    await page.locator("#cf-review-verdict").selectOption("approve");
    await page.getByTestId("end-review").click();
    // An end request with no review before it fails here, not at the time limit.
    assert.equal(await Promise.race([reached, ended]), "review", "End review sent the end request without the review");
    // Long enough for an end request the page should not send yet.
    await page.waitForTimeout(500);
    assert.deepEqual(sent.map(({ step }) => step), ["review"], "the end request went out before the review was answered");
    release();
    await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
    assert.deepEqual(sent.map(({ step, body }) => [step, body?.verdict, body?.notes.length]), [["review", "approve", 0], ["end", undefined, undefined]],
      "the verdict did not reach the service before the session ended");
    assert.deepEqual(questions, ["End this review? Your verdict, Approve, is sent first, then this window closes."]);
    assert.equal(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY), null, "the draft outlived the review");
  });

  for (const { name, note, question } of [
    { name: "a verdict and a summary", note: false, question: "End this review? Your verdict, Approve, and your summary are sent first, then this window closes." },
    { name: "a note, a verdict and a summary", note: true, question: "End this review? Your 1 draft note, your verdict, Approve, and your summary are sent first, then this window closes." },
  ]) {
    await run(`the question before the end names ${name}`, async (page, sent) => {
      const questions = [];
      page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
      if (note) await saveDocumentNote(page, "A saved note.");
      await page.locator("#cf-review-verdict").selectOption("approve");
      await page.locator("#cf-review-instruction").fill("The summary.");
      await page.getByTestId("end-review").click();
      await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
      assert.deepEqual(questions, [question]);
      assert.deepEqual(sent.map(({ step, body }) => [step, body?.instruction]), [["review", "The summary."], ["end", undefined]]);
    });
  }

  await run("a verdict chosen by mistake can be taken back, and End review then ends alone", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    await page.locator("#cf-review-verdict").selectOption("approve");
    await page.locator("#cf-review-verdict").selectOption("");
    assert.equal(await page.locator("#cf-review-verdict").inputValue(), "");
    await page.getByTestId("end-review").click();
    await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
    assert.deepEqual(sent.map(({ step }) => step), ["end"]);
    assert.deepEqual(questions, ["End this review? This window closes and the session ends."]);
  });

  await run("End review refuses Approve with notes without a note, as Submit review does", async (page, sent) => {
    let asked = false;
    page.on("dialog", (dialog) => { asked = true; void dialog.dismiss(); });
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    assert.equal(await page.getByTestId("submit-all").isDisabled(), true, "Submit review took Approve with notes without a note");
    await page.getByTestId("end-review").click();
    await page.getByTestId("verdict-error").waitFor();
    assert.equal(await page.getByTestId("verdict-error").innerText(), "Add a note, or choose another verdict.");
    assert.equal(asked, false, "End review asked to end");
    assert.deepEqual(sent, []);
    assert.equal(await page.locator("#cf-review-verdict").inputValue(), "approve_with_notes");
  });

  // The page is at revision 1; a draft from revision 0, or one that names no
  // revision, was written for an older document.
  for (const { name, revision, notice } of [
    { name: "an older revision", revision: 0, notice: "Restored your draft of revision 0. Your verdict for the earlier version does not count for this one. Choose it again." },
    { name: "no revision", revision: undefined, notice: "Restored your draft. Your verdict for the earlier version does not count for this one. Choose it again." },
  ]) {
    await run(`a verdict from a draft of ${name} is chosen again, and the summary stays`, async (page) => {
      await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), {
        key: DRAFT_KEY,
        value: JSON.stringify({ ...(revision === undefined ? {} : { revision }), notes: [], verdict: "approve", instruction: "Keep this." }),
      });
      await reload(page);
      assert.deepEqual(await shownReview(page), { verdict: "", summary: "Keep this.", notes: [] });
      assert.equal(await page.getByTestId("restore-notice").locator("span").textContent(), notice);
    });
  }

  // A reviewer who chose only a verdict learns that it was cleared without
  // opening Comment, and again before the session ends unsent.
  const CLEARED = "Your verdict for the earlier version does not count for this one.";
  const AGAIN = `${CLEARED} Choose it again.`;
  const storedDraft = async (page) => JSON.parse(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY) ?? "null");

  // The mark of a cleared verdict is stored with the draft, never the old
  // verdict, so a second reload still names it.
  await run("a verdict cleared for a draft with only a verdict is named after two reloads", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), {
      key: DRAFT_KEY,
      value: JSON.stringify({ revision: 0, notes: [], verdict: "approve", instruction: "" }),
    });
    await reload(page);
    await reload(page);
    assert.equal((await shownReview(page)).verdict, "", "the old verdict came back as chosen");
    assert.equal(await page.locator("[data-testid=verdict-cleared] span").first().textContent(), CLEARED);
    const kept = await storedDraft(page);
    assert.deepEqual({ verdict: kept?.verdict, mark: kept?.verdictCleared }, { verdict: "", mark: true }, "the draft lost the mark or kept the old verdict");
    await page.getByTestId("end-review").click();
    await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
    assert.deepEqual(questions, [`End this review? ${CLEARED} This window closes and the session ends.`]);
    assert.deepEqual(sent.map(({ step }) => step), ["end"]);
    assert.equal(await storedDraft(page), null, "the mark outlived the session");
  });

  await run("a verdict cleared for a draft with notes is named after two reloads, until one is chosen", async (page) => {
    await saveDocumentNote(page, "A saved note.");
    const draft = await storedDraft(page);
    await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), {
      key: DRAFT_KEY,
      value: JSON.stringify({ ...draft, revision: 0, verdict: "approve" }),
    });
    await reload(page);
    await reload(page);
    assert.deepEqual(await shownReview(page), { verdict: "", summary: "", notes: ["A saved note."] });
    assert.equal(await page.getByTestId("restore-notice").locator("span").textContent(), `Restored 1 note from your draft. ${AGAIN}`);
    assert.equal((await storedDraft(page))?.verdictCleared, true);
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    assert.equal((await storedDraft(page))?.verdictCleared, undefined, "a chosen verdict kept the mark");
    await reload(page);
    assert.equal(await page.locator("[data-testid=verdict-cleared]").count(), 0, "the notice came back after a verdict was chosen");
  });

  await run("a cleared verdict is named at once and in the question before the end", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), {
      key: DRAFT_KEY,
      value: JSON.stringify({ revision: 0, notes: [], verdict: "approve", instruction: "" }),
    });
    const stale = JSON.stringify({ revision: 0, notes: [], verdict: "approve", instruction: "" });
    const notice = page.getByTestId("verdict-cleared");
    // A new verdict takes the notice away.
    await reload(page);
    assert.equal(await notice.locator("span").textContent(), CLEARED);
    await page.locator("#cf-review-verdict").selectOption("approve");
    await notice.waitFor({ state: "detached", timeout: 60_000 });
    // No other text still asks for it, also once the review is sent.
    const asks = async () => (await page.locator("body").innerText()).includes(CLEARED);
    assert.equal(await asks(), false, "a text still names the cleared verdict after a new one");
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").first().waitFor();
    assert.equal(await asks(), false, "a text beside Review sent names the cleared verdict");
    // With the notes closed, the notice shows at once, and Dismiss closes it.
    await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), { key: DRAFT_KEY, value: stale });
    await page.reload({ waitUntil: "networkidle" });
    await notice.waitFor({ timeout: 60_000 });
    assert.equal(await notice.locator("span").textContent(), CLEARED);
    assert.equal(await page.locator("#cf-feedback-panel[data-open='true']").count(), 0, "the notice needed Comment open");
    await notice.getByRole("button", { name: "Dismiss cleared verdict notice" }).click();
    await notice.waitFor({ state: "detached", timeout: 60_000 });
    // On a short phone screen with Comment open, the panel names the cleared
    // verdict and nothing floats; with Comment closed the notice floats, and
    // a message that stays never lies over it.
    await page.setViewportSize({ width: 390, height: 500 });
    await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), { key: DRAFT_KEY, value: stale });
    await reload(page);
    if (await page.getByTestId("notes-expand").isVisible() && (await page.getByTestId("notes-dock").getAttribute("data-expanded")) !== "true") {
      await page.getByTestId("notes-expand").click();
    }
    const inPanel = page.locator("#cf-feedback-panel [data-testid=verdict-cleared]");
    const floating = page.locator(".cf-review-sent:not(.in-rail)[data-testid=verdict-cleared]");
    await inPanel.waitFor({ timeout: 60_000 });
    assert.equal(await inPanel.locator("span").textContent(), CLEARED);
    assert.equal(await floating.count(), 0, "a notice floated over the open panel");
    // It stays in the panel, not for a few seconds only.
    await page.waitForTimeout(9_000);
    assert.equal(await inPanel.count(), 1, "the panel lost the cleared verdict while open");
    await page.getByTestId("comment-leave").click();
    await floating.waitFor({ timeout: 60_000 });
    assert.equal(await inPanel.count(), 0);
    // A failed End review leaves a message that stays; the notice stays too,
    // in a box apart from it.
    await page.route("**/app/api/session/end", (route) => route.fulfill({ status: 500, contentType: "text/plain", body: "the end failed" }));
    await page.getByTestId("end-review").click();
    const message = page.getByTestId("toast");
    await message.getByText(/^The review was not ended: .*the end failed/u).waitFor();
    assert.equal(await floating.count(), 1, "the notice went away under the message");
    const [a, b] = [await floating.boundingBox(), await message.boundingBox()];
    const apart = a.y + a.height <= b.y || b.y + b.height <= a.y || a.x + a.width <= b.x || b.x + b.width <= a.x;
    assert.ok(apart, `the message lies over the notice: notice ${JSON.stringify(a)}, message ${JSON.stringify(b)}`);
    // The question before the end still names the cleared verdict.
    assert.deepEqual(questions, [`End this review? ${CLEARED} This window closes and the session ends.`]);
    assert.deepEqual(sent.map(({ step }) => step), ["review"]);
  });

  await run("a new verdict after a cleared one leaves the question as it is", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    await page.evaluate(({ key, value }) => sessionStorage.setItem(key, value), {
      key: DRAFT_KEY,
      value: JSON.stringify({ revision: 0, notes: [], verdict: "approve", instruction: "" }),
    });
    await reload(page);
    await page.locator("#cf-review-verdict").selectOption("request_changes");
    await page.locator("#cf-review-instruction").fill("Name the owner.");
    await page.getByTestId("end-review").click();
    await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
    assert.deepEqual(questions, ["End this review? Your verdict, Request changes, and your summary are sent first, then this window closes."]);
    assert.deepEqual(sent.map(({ step }) => step), ["review", "end"]);
  });

  for (const { name, answer, notice } of [
    { name: "the answer is lost", answer: (route) => route.abort("connectionreset"), notice: "Receipt could not be confirmed. Your draft is kept; submit it again." },
    { name: "the service refuses it", answer: (route) => route.fulfill({ status: 422, contentType: "text/plain", body: "the review was refused" }), notice: /^Review was not submitted: .*the review was refused.* Your draft notes are unchanged\.$/u },
  ]) {
    await run(`End review keeps the session and the verdict when ${name}`, async (page, sent) => {
      page.on("dialog", (dialog) => { void dialog.accept(); });
      await page.route("**/app/api/reviews", answer);
      await page.locator("#cf-review-verdict").selectOption("approve");
      await page.getByTestId("end-review").click();
      await page.getByTestId("toast").getByText(notice).waitFor();
      await page.locator("[data-testid=submit-all]:not([disabled])").waitFor();
      assert.deepEqual(sent.map(({ step }) => step), [], "the session ended with the verdict unsent");
      assert.equal(await page.locator("#cf-review-verdict").inputValue(), "approve");
      assert.equal(JSON.parse(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY) ?? "{}").verdict, "approve", "the draft lost the verdict");
    });
  }

  await run("End review with neither verdict nor note ends the session alone", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    await page.getByTestId("end-review").click();
    await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
    assert.deepEqual(sent.map(({ step }) => step), ["end"]);
    assert.deepEqual(questions, ["End this review? This window closes and the session ends."]);
  });

  await run("End review without a verdict keeps the session and the note that was being saved", async (page, sent) => {
    let asked = false;
    page.on("dialog", (dialog) => { asked = true; void dialog.dismiss(); });
    await startAreaNote(page, "The last note.");
    await pressTwice(page, "end-review");
    await page.evaluate(() => window.__gates.blob.release());
    await page.locator("[data-testid=note-row]").waitFor();
    assert.equal(asked, false, "End review asked to end without a verdict");
    await page.getByTestId("verdict-error").waitFor();
    assert.equal(await page.getByTestId("verdict-error").innerText(), "Choose a verdict first.");
    assert.deepEqual(await shownReview(page), { ...EMPTY, notes: ["The last note."] });
    assert.deepEqual(sent, []);
  });

  for (const { button, steps } of [
    { button: "end-review", steps: ["review", "end"] },
    { button: "submit-all", steps: ["review"] },
  ]) {
    await run(`${button} keeps an editor with unsaved text open`, async (page, sent) => {
      const questions = [];
      page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
      const text = page.getByTestId("composer-text");
      const assertHeld = async (typed) => {
        await pressTwice(page, button);
        // Either the editor speaks up or the review leaves.
        await page.locator("[data-testid=discard-prompt], [data-testid=review-sent], [data-testid=toast]").first().waitFor();
        assert.deepEqual({ questions, sent }, { questions: [], sent: [] }, "the review left while the editor held unsaved text");
        assert.equal(await page.getByTestId("discard-prompt").locator("p").innerText(), "This note is not saved yet.");
        assert.equal(await text.inputValue(), typed);
      };
      await page.locator("#cf-review-verdict").selectOption("approve");
      await page.getByTestId("tool-whole-doc").click();
      await text.fill("A new note.");
      await assertHeld("A new note.");
      await page.getByRole("button", { name: "Keep writing" }).click();
      await page.getByTestId("composer-save").click();
      await page.getByTestId("composer").waitFor({ state: "detached" });
      // An edit of a saved note is unsaved text as well.
      await page.getByTestId("note-edit").click();
      await text.fill("An edited note.");
      await assertHeld("An edited note.");
      await page.getByTestId("composer-save").click();
      await page.getByTestId("composer").waitFor({ state: "detached" });
      // An editor whose text is the saved note holds nothing back.
      await page.getByTestId("note-edit").click();
      await text.waitFor();
      await pressTwice(page, button);
      if (steps.includes("end")) await page.getByTestId("toast").getByText("Review ended. This window closes now.").waitFor();
      else await page.getByTestId("review-sent").waitFor();
      assert.deepEqual(sent.map(({ step }) => step), steps);
      assert.deepEqual(sent[0].body.notes.map((note) => note.body), ["An edited note."]);
    });
  }

  await run("the end of a save leaves a second editor and its text alone", async (page) => {
    await startAreaNote(page, "The first note.");
    await startSecondNote(page, "The second note.");
    await page.evaluate(() => window.__gates.blob.release());
    await page.getByTestId("note-row").waitFor();
    assert.equal(await page.getByTestId("composer").count(), 1, "the first save closed the second editor");
    assert.equal(await page.getByTestId("composer-text").inputValue(), "The second note.");
    await page.getByTestId("composer-save").click();
    await page.getByTestId("composer").waitFor({ state: "detached" });
    assert.deepEqual((await shownReview(page)).notes, ["The first note.", "The second note."]);
  });

  await run("End review waits for the first note and then keeps the second editor open", async (page, sent) => {
    const questions = [];
    page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
    await page.locator("#cf-review-verdict").selectOption("approve");
    await startAreaNote(page, "The first note.");
    await startSecondNote(page, "The second note.");
    await pressTwice(page, "end-review");
    await page.evaluate(() => window.__gates.blob.release());
    await page.getByTestId("note-row").waitFor();
    assert.deepEqual({ questions, sent }, { questions: [], sent: [] }, "the review left while the second editor held unsaved text");
    assert.equal(await page.getByTestId("discard-prompt").locator("p").innerText(), "This note is not saved yet.");
    assert.equal(await page.getByTestId("composer-text").inputValue(), "The second note.");
    assert.deepEqual((await shownReview(page)).notes, ["The first note."]);
  });

  // The open editor asks before anything takes its place.
  const assertAsks = async (page, typed) => {
    await page.getByTestId("discard-prompt").waitFor({ timeout: 60_000 });
    assert.equal(await page.getByTestId("discard-prompt").locator("p").innerText(), "This note is not saved yet.");
    assert.equal(await page.getByTestId("composer-text").inputValue(), typed);
    await page.getByRole("button", { name: "Keep writing" }).click();
    await page.getByTestId("discard-prompt").waitFor({ state: "detached" });
  };

  await run("text added while a note is being saved stays in the editor", async (page) => {
    await startAreaNote(page, "The first words.");
    await page.getByTestId("composer-text").fill("The first words. And more.");
    await page.evaluate(() => window.__gates.blob.release());
    await page.getByTestId("note-row").waitFor();
    assert.equal(await page.getByTestId("composer").count(), 1, "the end of the save closed the editor over new text");
    assert.equal(await page.getByTestId("composer-text").inputValue(), "The first words. And more.");
    await page.getByTestId("composer-save").click();
    await page.getByTestId("composer").waitFor({ state: "detached" });
    assert.deepEqual((await shownReview(page)).notes, ["The first words. And more."]);
  });

  await run("turning Comment off asks before it drops unsaved text", async (page) => {
    await page.getByTestId("tool-whole-doc").click();
    await page.getByTestId("composer-text").fill("Still writing.");
    for (const button of ["comment-leave", "comment-btn"]) {
      await page.getByTestId(button).click();
      await assertAsks(page, "Still writing.");
    }
    await page.getByTestId("composer-save").click();
    await page.getByTestId("composer").waitFor({ state: "detached" });
    // An editor whose text is the saved note does not hold Comment on, also
    // when a shortcut key turns it off.
    await page.getByTestId("note-edit").click();
    await page.getByTestId("composer-text").waitFor();
    await page.getByTestId("comment-leave").focus();
    await page.keyboard.press("c");
    await page.getByTestId("composer").waitFor({ state: "detached", timeout: 60_000 });
  });

  await run("Whole document and a note in the list ask before they drop unsaved text", async (page) => {
    await saveDocumentNote(page, "A saved note.");
    await page.getByTestId("tool-whole-doc").click();
    await page.getByTestId("composer-text").fill("Still writing.");
    for (const button of ["tool-whole-doc", "note-row", "note-edit"]) {
      await page.getByTestId(button).evaluate((element) => element.click());
      await assertAsks(page, "Still writing.");
    }
    await page.getByTestId("composer-save").click();
    await page.getByTestId("composer").waitFor({ state: "detached" });
    assert.deepEqual((await shownReview(page)).notes, ["A saved note.", "Still writing."]);
  });

  await run("the text of an open editor comes back after a reload", async (page) => {
    const reloadOpenEditor = async (typed) => {
      await page.reload({ waitUntil: "networkidle" });
      await page.getByTestId("composer-text").waitFor({ timeout: 60_000 });
      assert.equal(await page.getByTestId("composer-text").inputValue(), typed);
      await page.getByTestId("composer-save").click();
      await page.getByTestId("composer").waitFor({ state: "detached" });
      assert.deepEqual((await shownReview(page)).notes, [typed]);
    };
    await page.getByTestId("tool-whole-doc").click();
    await page.getByTestId("composer-text").fill("A new note.");
    await reloadOpenEditor("A new note.");
    await page.getByTestId("note-edit").click();
    await page.getByTestId("composer-text").fill("An edited note.");
    await reloadOpenEditor("An edited note.");
    // Discarded text stays gone.
    await page.getByTestId("tool-whole-doc").click();
    await page.getByTestId("composer-text").fill("Discarded.");
    await page.getByTestId("composer-cancel").click();
    await page.getByTestId("discard-note").click();
    await page.getByTestId("composer").waitFor({ state: "detached" });
    await reload(page);
    assert.equal(await page.getByTestId("composer").count(), 0, "the reload brought back discarded text");
  });

  // Submit or End was pressed: either the editor speaks up or the review leaves.
  const assertEmptiedHeld = async (page, sent, questions) => {
    await page.locator("[data-testid=discard-prompt], [data-testid=review-sent], [data-testid=toast]").first().waitFor();
    assert.deepEqual({ questions, sent }, { questions: [], sent: [] }, "the review left with the old text of an emptied note");
    assert.equal(await page.getByTestId("discard-prompt").locator("p").innerText(), "This note is not saved yet.");
    assert.equal(await page.getByTestId("composer-text").inputValue(), "");
  };

  for (const button of ["end-review", "submit-all"]) {
    await run(`${button} asks about a note that was emptied`, async (page, sent) => {
      const questions = [];
      page.on("dialog", (dialog) => { questions.push(dialog.message()); void dialog.accept(); });
      await page.locator("#cf-review-verdict").selectOption("approve");
      await saveDocumentNote(page, "The old words.");
      await page.getByTestId("note-edit").click();
      await page.getByTestId("composer-text").fill("");
      await pressTwice(page, button);
      await assertEmptiedHeld(page, sent, questions);
      // Discard leaves the note as it was saved.
      await page.getByTestId("discard-note").click();
      await page.getByTestId("composer").waitFor({ state: "detached" });
      assert.deepEqual((await shownReview(page)).notes, ["The old words."]);
    });
  }

  await run("Submit review asks about a note that was emptied while it was being saved", async (page, sent) => {
    await page.locator("#cf-review-verdict").selectOption("approve");
    await startAreaNote(page, "The old words.");
    await page.getByTestId("composer-text").fill("");
    await pressTwice(page, "submit-all");
    await page.evaluate(() => window.__gates.blob.release());
    await assertEmptiedHeld(page, sent, []);
    assert.deepEqual((await shownReview(page)).notes, ["The old words."]);
  });

  for (const [button, place] of [["note-remove", "in the list"], ["composer-delete", "in the editor"]]) {
    await run(`Remove ${place} closes the editor, and Undo brings back its text`, async (page) => {
      await saveDocumentNote(page, "The old words.");
      await page.getByTestId("note-edit").click();
      await page.getByTestId("composer-text").fill("The new words.");
      await page.getByTestId(button).evaluate((element) => element.click());
      await page.getByTestId("composer").waitFor({ state: "detached", timeout: 60_000 });
      assert.deepEqual((await shownReview(page)).notes, []);
      await page.getByTestId("undo-remove").click();
      assert.deepEqual((await shownReview(page)).notes, ["The new words."]);
    });
  }

  // A8: before the repair Undo held only the last removed note, in page
  // memory: a second removal or a reload lost the first for good.
  await run("every removed draft note comes back, also after a reload, until the review is sent", async (page, sent) => {
    for (const body of ["The first note.", "The second note.", "The third note."]) await saveDocumentNote(page, body);
    await page.getByTestId("note-remove").first().evaluate((element) => element.click());
    await page.getByTestId("note-remove").first().evaluate((element) => element.click());
    assert.deepEqual((await shownReview(page)).notes, ["The third note."]);
    assert.match(await page.getByTestId("undo-bar").innerText(), /^2 notes removed\./u);
    await reload(page);
    await page.getByTestId("undo-remove").click();
    await page.getByTestId("undo-remove").click();
    assert.deepEqual((await shownReview(page)).notes, ["The first note.", "The second note.", "The third note."], "a removed note did not come back");
    assert.equal(await page.getByTestId("undo-bar").count(), 0, "Undo stayed with nothing to bring back");

    await page.getByTestId("note-remove").first().evaluate((element) => element.click());
    await page.locator("#cf-review-verdict").selectOption("approve_with_notes");
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    assert.deepEqual(sent.at(-1).body.notes.map((note) => note.body), ["The second note.", "The third note."]);
    await reload(page);
    assert.equal(await page.getByTestId("undo-bar").count(), 0, "a note removed before the review was sent came back after it");
  });

  await run("a sent review closes the editor of a note it took", async (page) => {
    await page.locator("#cf-review-verdict").selectOption("approve");
    await saveDocumentNote(page, "A saved note.");
    await page.getByTestId("note-edit").click();
    await page.getByTestId("composer-text").waitFor();
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    // Left open, its Save would say "Note updated." of a note that is gone.
    assert.equal(await page.getByTestId("composer").count(), 0, "the editor of a sent note stayed open");
    assert.equal(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY), null, "the draft outlived the review");
  });

  // Answers each review in turn: null loses the answer after the service has
  // the request, a function makes the answer from the request.
  const answerReviews = async (page, answers) => {
    const posts = [];
    await page.route("**/app/api/reviews", async (route) => {
      const body = route.request().postDataJSON();
      const answer = answers[posts.length];
      posts.push(body);
      if (answer) await route.fulfill(answer(body));
      else await route.abort("connectionreset");
    });
    return posts;
  };
  const received = ({ event_id }, state = "received") => ({ status: 200, contentType: "application/json", body: JSON.stringify({ event_id, state }) });
  const refused = ({ event_id }) => ({ status: 400, contentType: "text/plain", body: `presentation state is corrupt: feedback event id ${event_id} ${REFUSAL}` });
  // Keeps reviews as the service does (append_feedback in state.rs): a known
  // number is a duplicate with the same request and refused with any other.
  // The answer to the first review is lost after it is stored. The answer to a
  // known number waits for `answered`.
  const storeReviews = async (page, answered) => {
    const stored = new Map();
    await page.route("**/app/api/reviews", async (route) => {
      const text = route.request().postData();
      const body = JSON.parse(text);
      const known = stored.get(body.event_id);
      if (known !== undefined) {
        await answered;
        await route.fulfill(known === text ? received(body, "duplicate") : refused(body));
        return;
      }
      stored.set(body.event_id, text);
      if (stored.size === 1) await route.abort("connectionreset");
      else await route.fulfill(received(body));
    });
    return () => [...stored.values()].map((text) => JSON.parse(text));
  };
  const submitUnanswered = async (page) => {
    await page.getByTestId("submit-all").click();
    await page.getByTestId("toast").getByText("Your draft").waitFor();
  };
  // Takes withdrawals as the service does, each answered after `answered`.
  // Earlier feedback lists the stored review in the place of a fixture's.
  const takeWithdrawals = async (page, stored, answered) => {
    const withdrawn = [];
    await page.route("**/app/api/threads/list", async (route) => {
      const response = await route.fetch();
      const [review] = stored();
      const text = await response.text();
      await route.fulfill({ response, body: review ? text.replace("019f9b53-a341-7fa7-84c2-5f198ceea016", review.event_id) : text });
    });
    await page.route("**/app/api/notes/tombstone", async (route) => {
      withdrawn.push(route.request().postDataJSON().target);
      await answered;
      await route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
    });
    return withdrawn;
  };
  // Asks to withdraw the first note of a review, and returns the button that confirms it.
  const askToWithdraw = async (page, target) => {
    const thread = page.locator(`[data-thread="${target}"]`);
    await page.locator("#cf-feedback-history-title").click();
    await thread.getByRole("button", { name: "Withdraw note", exact: true }).first().click();
    return thread.getByTestId("withdraw-confirm").getByRole("button", { name: "Withdraw", exact: true });
  };
  // The page takes input again: nothing is on its way.
  const settled = (page) => page.locator("[data-testid=submit-all]:not([disabled])").waitFor();
  // Presses a button in one step, whether or not the page has disabled it.
  const press = (button) => button.evaluate((element) => element.click());
  const gate = () => {
    let open;
    const opened = new Promise((done) => { open = done; });
    return { open, opened };
  };

  await run("a review whose answer was lost keeps its number over a reload", async (page) => {
    const posts = await answerReviews(page, [null, null, received]);
    await page.locator("#cf-review-verdict").selectOption("approve");
    await page.locator("#cf-review-instruction").fill("The summary.");
    await submitUnanswered(page);
    await reload(page);
    await submitUnanswered(page);
    assert.equal(posts[1].event_id, posts[0].event_id, "the second try has another number, so the service records the review twice");
    // Another review is another number.
    await page.locator("#cf-review-instruction").fill("Another summary.");
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    assert.notEqual(posts[2].event_id, posts[0].event_id, "a changed review was sent under the old number");
    assert.equal(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY), null, "the draft outlived the review");
  });

  await run("a second try without the picture ends when the service has the review", async (page) => {
    // The service refuses a known number whose content differs, and after a
    // reload the note has no picture any more. The page reads these words.
    assert.ok((await readFile(new URL("../../src/state.rs", import.meta.url), "utf8")).includes(`"feedback event id {} ${REFUSAL}"`), "the service words this refusal differently now");
    const posts = await answerReviews(page, [null, (body) => body.event_id === posts[0].event_id ? refused(body) : received(body)]);
    await page.locator("#cf-review-verdict").selectOption("approve");
    await startAreaNote(page, "A note with a picture.");
    await page.evaluate(() => window.__gates.blob.release());
    await page.getByTestId("note-row").waitFor();
    await submitUnanswered(page);
    await reload(page);
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    assert.deepEqual(posts.map(({ notes }) => Boolean(notes[0].excerpt?.image)), [true, false]);
    assert.equal(posts[1].event_id, posts[0].event_id, "the second try has another number, so the service records the note twice");
    assert.deepEqual(await shownReview(page), EMPTY);
    assert.equal(await page.evaluate((key) => sessionStorage.getItem(key), DRAFT_KEY), null, "the draft outlived the review");
  });

  await run("a review sent again on a newer revision is stored for that revision", async (page) => {
    const stored = await storeReviews(page);
    await page.locator("#cf-review-verdict").selectOption("approve");
    await page.locator("#cf-review-instruction").fill("The summary.");
    await submitUnanswered(page);
    await page.route((url) => url.pathname === "/app", async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, body: (await response.text()).replace('"revision":1,', '"revision":2,') });
    });
    await reload(page);
    assert.match(await page.locator(".cf-revision").innerText(), /2$/, "the page did not load the newer revision");
    // The service may hold the earlier review: the words claim nothing about it.
    assert.equal(await page.getByTestId("restore-notice").locator("span").textContent(),
      "Restored your draft of revision 1. Your verdict for the earlier version does not count for this one. Choose it again.");
    assert.equal((await page.locator("body").innerText()).includes("not sent"), false, "the page says the earlier review was not sent");
    // The verdict was cleared with the newer revision: Submit asks for it.
    await page.getByTestId("submit-all").click();
    await page.getByTestId("verdict-error").waitFor();
    assert.equal(await page.getByTestId("verdict-error").innerText(), "Choose a verdict first.");
    assert.equal(stored().length, 1, "Submit sent a review without a verdict");
    await page.locator("#cf-review-verdict").selectOption("approve");
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    assert.deepEqual(stored().map(({ revision, instruction }) => [revision, instruction]), [[1, "The summary."], [2, "The summary."]],
      "the page cleared a review the service has for the older revision only");
  });

  // The agent no longer sees the words of a withdrawn note, so the draft that
  // still holds them is a new review. A note of another review changes nothing.
  for (const { of, own, reviews } of [
    { of: "that review", own: true, reviews: [["The note."], ["The note."]] },
    { of: "another review", own: false, reviews: [["The note."]] },
  ]) {
    await run(`after a lost answer, withdrawing a note of ${of} ${own ? "sends the draft as a new one" : "keeps the number"}`, async (page) => {
      const stored = await storeReviews(page);
      const withdrawn = await takeWithdrawals(page, stored);
      await page.locator("#cf-review-verdict").selectOption("approve");
      await saveDocumentNote(page, "The note.");
      await submitUnanswered(page);
      await reload(page);
      const target = own ? stored()[0].event_id : "019f9b53-a341-7fa7-84c2-5f198ceea015";
      await (await askToWithdraw(page, target)).click();
      await page.locator(".cf-dock .cf-status", { hasText: "Note withdrawn" }).waitFor();
      assert.deepEqual(withdrawn, [target]);
      await page.getByTestId("submit-all").click();
      await page.getByTestId("review-sent").waitFor();
      assert.deepEqual(stored().map(({ notes }) => notes.map((note) => note.body)), reviews);
    });
  }

  // A withdrawal can make a second try a new review, so the two never pass
  // each other on the way: the one begun first ends before the other starts.
  for (const button of ["submit-all", "end-review"]) {
    await run(`${button} sends nothing while a withdrawal is on its way, and the draft stays`, async (page, sent) => {
      page.on("dialog", (dialog) => void dialog.accept());
      const answer = gate();
      const stored = await storeReviews(page);
      await takeWithdrawals(page, stored, answer.opened);
      await page.locator("#cf-review-verdict").selectOption("approve");
      await saveDocumentNote(page, "The note.");
      await submitUnanswered(page);
      await reload(page);
      const withdraw = await askToWithdraw(page, stored()[0].event_id);
      await Promise.all([page.waitForRequest("**/app/api/notes/tombstone"), withdraw.click()]);
      await press(page.getByTestId(button));
      await Promise.all([page.waitForResponse("**/app/api/notes/tombstone"), answer.open()]);
      await settled(page);
      assert.deepEqual((await shownReview(page)).notes, ["The note."], "the draft went with a review whose note was withdrawn");
      assert.deepEqual(sent, [], "the session was ended");
      await page.getByTestId("submit-all").click();
      await page.getByTestId("review-sent").waitFor();
      assert.deepEqual(stored().map(({ notes }) => notes.map((note) => note.body)), [["The note."], ["The note."]]);
    });
  }

  await run("a withdrawal does not start while a second try is on its way", async (page) => {
    const answer = gate();
    const stored = await storeReviews(page, answer.opened);
    const withdrawn = await takeWithdrawals(page, stored);
    await page.locator("#cf-review-verdict").selectOption("approve");
    await saveDocumentNote(page, "The note.");
    await submitUnanswered(page);
    await reload(page);
    const withdraw = await askToWithdraw(page, stored()[0].event_id);
    await Promise.all([page.waitForRequest("**/app/api/reviews"), page.getByTestId("submit-all").click()]);
    await press(withdraw);
    answer.open();
    await page.getByTestId("review-sent").waitFor();
    assert.deepEqual(withdrawn, [], "a note was withdrawn while the page confirmed its review");
  });

  await run("a refused second try keeps a picture the service may not have", async (page) => {
    // A limit the picture passes until it is made smaller. The first try cannot
    // read the picture and leaves it out; the second can.
    await page.route((url) => url.pathname === "/app", async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, body: (await response.text()).replace('"max_payload_bytes":262144', '"max_payload_bytes":20000') });
    });
    await reload(page);
    await page.evaluate(() => {
      const draw = HTMLCanvasElement.prototype.toDataURL;
      // 0.82 is the quality a note's picture is first made at; bytes after the end of a JPEG are ignored.
      HTMLCanvasElement.prototype.toDataURL = function padded(type, quality) {
        const url = draw.call(this, type, quality);
        return quality === 0.82 ? url.replace(/=+$/u, "").padEnd("data:image/jpeg;base64,".length + 28_000, "A") : url;
      };
      const decode = HTMLImageElement.prototype.decode;
      HTMLImageElement.prototype.decode = function unreadable() {
        HTMLImageElement.prototype.decode = decode;
        return Promise.reject(new Error("the picture cannot be read"));
      };
    });
    const stored = await storeReviews(page);
    const pictures = () => stored().map(({ notes }) => Boolean(notes[0].excerpt?.image));
    await page.locator("#cf-review-verdict").selectOption("approve");
    await startAreaNote(page, "A note with a picture.");
    await page.evaluate(() => window.__gates.blob.release());
    await page.getByTestId("note-row").waitFor();
    await submitUnanswered(page);
    assert.deepEqual(pictures(), [false], "the first try carried the picture, so this case shows nothing");
    await Promise.all([page.waitForResponse("**/app/api/reviews"), page.getByTestId("submit-all").click()]);
    await settled(page);
    assert.deepEqual((await shownReview(page)).notes, ["A note with a picture."], "the page cleared a note whose picture the service does not have");
    assert.match(await page.getByTestId("toast").innerText(), /earlier version of this review was received.*Your draft is kept/);
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    assert.deepEqual(pictures(), [false, true]);
  });

  // Only a refusal says that the review was not submitted. Without a readable
  // answer the service may have stored it.
  const unconfirmed = /^Receipt could not be confirmed\. Your draft is kept/;
  for (const { name, answer, says } of [
    { name: "a lost answer says that receipt is not confirmed", answer: null, says: unconfirmed },
    { name: "an unreadable answer says that receipt is not confirmed", answer: () => ({ status: 200, contentType: "text/plain", body: "stored" }), says: unconfirmed },
    { name: "a refusal keeps its own words", answer: () => ({ status: 503, contentType: "application/json", body: '{"error":"store_unavailable","message":"The store is full."}' }), says: /^Review was not submitted: The store is full\./ },
  ]) {
    await run(`${name}, and the draft stays`, async (page) => {
      await answerReviews(page, [answer]);
      await page.locator("#cf-review-verdict").selectOption("approve");
      await page.locator("#cf-review-instruction").fill("The summary.");
      await submitUnanswered(page);
      assert.match(await page.getByTestId("toast").innerText(), says);
      const kept = { verdict: "approve", summary: "The summary.", notes: [] };
      assert.deepEqual(await shownReview(page), kept);
      await reload(page);
      assert.deepEqual(await shownReview(page), kept, "the reload lost the draft");
    });
  }

  await run("a reload while a note is being saved keeps it beside a second editor", async (page) => {
    await startAreaNote(page, "The first note.");
    await startSecondNote(page, "The second note.");
    await page.reload({ waitUntil: "networkidle" });
    await page.getByTestId("composer-text").waitFor();
    assert.equal(await page.getByTestId("composer-text").inputValue(), "The second note.");
    assert.deepEqual((await shownReview(page)).notes, ["The first note."]);
  });

  await run("a reload while a note is being saved brings it back once", async (page) => {
    await startAreaNote(page, "The only note.");
    await page.reload({ waitUntil: "networkidle" });
    assert.equal(await page.getByTestId("composer").count(), 0, "the note came back in an editor");
    await openNotes(page);
    assert.deepEqual((await shownReview(page)).notes, ["The only note."]);
  });

  assert.deepEqual(failures, [], `${failures.length} unsent review cases failed`);
}

/**
 * Makes the page's pictures wait on request. The page loads an image to make
 * a drawing's crop (a blob URL) and to re-encode a crop (decode); each waits
 * while its gate is held.
 */
export async function holdPictures(page) {
  await page.addInitScript(() => {
    const gate = () => {
      const state = { held: false, waiting: 0 };
      state.open = new Promise((done) => { state.release = () => { state.held = false; done(); }; });
      return state;
    };
    const gates = { blob: gate(), decode: gate() };
    window.__gates = gates;
    const decode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = async function held() {
      if (gates.decode.held) {
        gates.decode.waiting += 1;
        await gates.decode.open;
      }
      return decode.call(this);
    };
    const source = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src");
    Object.defineProperty(HTMLImageElement.prototype, "src", {
      configurable: true,
      get() { return source.get.call(this); },
      set(value) {
        if (gates.blob.held && String(value).startsWith("blob:")) {
          gates.blob.waiting += 1;
          void gates.blob.open.then(() => source.set.call(this, value));
          return;
        }
        source.set.call(this, value);
      },
    });
  });
}

/**
 * Saves an area note on the stage drawing, whose crop loads an image, and
 * returns while that save is still under way. Save is pressed twice.
 */
export async function startAreaNote(page, body) {
  await page.evaluate(() => { window.__gates.blob.held = true; });
  const stage = page.locator("figure[aria-label='Stage fixture'] svg");
  await stage.scrollIntoViewIfNeeded();
  const box = await stage.boundingBox();
  await page.keyboard.down("Shift");
  await page.mouse.move(box.x + 10, box.y + 6);
  await page.mouse.down();
  await page.mouse.move(box.x + 200, box.y + 30, { steps: 10 });
  await page.mouse.up();
  await page.keyboard.up("Shift");
  await page.getByTestId("float-comment").click();
  await page.getByTestId("composer-text").fill(body);
  await pressTwice(page, "composer-save");
  await page.waitForFunction(() => window.__gates.blob.waiting > 0);
  assert.equal(await page.getByTestId("composer").count(), 1, "the held save finished early");
}

// Leaves the editor whose note is still being saved and writes another note.
async function startSecondNote(page, body) {
  await page.getByTestId("composer-cancel").click();
  await page.getByTestId("discard-note").click();
  await page.getByTestId("composer").waitFor({ state: "detached" });
  await page.getByTestId("tool-whole-doc").click();
  await page.getByTestId("composer-text").fill(body);
}

// Two presses in one step: the second comes before the page can disable the
// button, so only the page's own guard can stop it.
async function pressTwice(page, button) {
  await page.getByTestId(button).evaluate((element) => { element.click(); element.click(); });
}

// The requests the page makes to send and to end the review, in order.
async function openFixture(page, origin) {
  const sent = [];
  await holdPictures(page);
  // The session stays open: the poll ends quietly instead of taking the
  // fixture's session_closed reply.
  await page.route("**/app/api/events/poll", (route) => route.fulfill({ status: 410, contentType: "application/json", body: "{}" }));
  await page.route("**/app/api/reviews", async (route) => {
    sent.push({ step: "review", body: route.request().postDataJSON() });
    await route.fulfill({ status: 200, contentType: "application/json", body: '{"event_id":"evt-unsent-review","state":"received"}' });
  });
  await page.route("**/app/api/session/end", async (route) => {
    sent.push({ step: "end" });
    await route.fulfill({ status: 200, contentType: "application/json", body: '{"state":"closed"}' });
  });
  await page.goto(`${origin}/app?case=unsent`, { waitUntil: "networkidle" });
  await openNotes(page);
  return sent;
}

async function openNotes(page) {
  await page.getByTestId("comment-btn").click();
  await page.locator("#cf-feedback-panel[data-open='true']").waitFor();
}

async function reload(page) {
  await page.reload({ waitUntil: "networkidle" });
  await openNotes(page);
}

async function saveDocumentNote(page, body) {
  await page.getByTestId("tool-whole-doc").click();
  await page.getByTestId("composer-text").fill(body);
  await page.getByTestId("composer-save").click();
  await page.getByTestId("composer").waitFor({ state: "detached" });
}

async function shownReview(page) {
  return {
    verdict: await page.locator("#cf-review-verdict").inputValue(),
    summary: await page.locator("#cf-review-instruction").inputValue(),
    notes: await page.getByTestId("note-row").locator(".b").allInnerTexts(),
  };
}
