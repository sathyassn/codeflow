import assert from "node:assert/strict";
import { cleanUpAfter } from "./browser-start.mjs";
import { assertNoPolicyViolations, recordPolicyViolations } from "./csp-violations.mjs";

/** Ends like `work`, or fails with the text of `message` after two seconds. */
async function withinTwoSeconds(work, message) {
  let timer;
  try {
    return await Promise.race([work, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(message())), 2000); })]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * After Comment mode takes the embedded frame out of hit-testing, the browser
 * can for a short time still send a press at that place into the frame. So the
 * mouse moves to the point first, and the check presses only once the page
 * itself has received that move on the figure. The limit is short, so that a
 * longer fault still fails the check.
 */
async function moveOntoFigure(page, { x, y }) {
  let stopped = false;
  let received = null;
  let seen;
  const arrive = async () => {
    seen = await page.evaluateHandle(() => {
      const state = { move: null };
      state.note = ({ clientX, clientY, target }) => {
        const name = target.id ? `${target.tagName}#${target.id}` : target.tagName;
        state.move = { x: clientX, y: clientY, target: name, inFigure: target.closest("#frame-figure") !== null };
      };
      addEventListener("pointermove", state.note, true);
      return state;
    });
    while (!stopped) {
      await page.mouse.move(x, y);
      if (stopped) return;
      received = await seen.evaluate((state) => state.move);
      // The browser may report whole pixels for a point between two of them.
      if (stopped || (received?.inFigure && Math.abs(received.x - x) < 1 && Math.abs(received.y - y) < 1)) return;
      await page.mouse.move(x + 1, y);
      if (stopped) return;
      await seen.evaluate((state) => { state.move = null; });
    }
  };
  const moves = arrive();
  const outcome = { failed: false, error: undefined };
  try {
    await withinTwoSeconds(moves, () => `The page received no pointermove at (${x}, ${y}) with a target in #frame-figure within 2 seconds, so the check did not press. `
      + `Received after the last move: ${received ? `(${received.x}, ${received.y}) on ${received.target}` : "nothing"}`);
  } catch (error) {
    outcome.failed = true;
    outcome.error = error;
  }
  stopped = true;
  const cleanUp = async () => {
    await moves.catch(() => {}); // the step under way ends first; its error is the outcome or came after it
    if (!seen) return;
    try {
      await seen.evaluate((state) => removeEventListener("pointermove", state.note, true));
    } finally {
      await seen.dispose();
    }
  };
  // When the cleanup fails as well, the error still names the first failure first.
  await cleanUpAfter(outcome, () => withinTwoSeconds(cleanUp(), () => "The pointermove listener was not removed within 2 seconds"));
}

/** Exercise native hit-testing, rather than a programmatic annotation click. */
export async function checkIframeComments(browser, origin) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  context.setDefaultTimeout(5000);
  try {
    const page = await context.newPage();
    await recordPolicyViolations(page);
    const reviews = [];
    await page.route("**/app/api/reviews", async (route) => {
      reviews.push(route.request().postDataJSON());
      await route.fulfill({ json: { event_id: "iframe-check", state: "received" } });
    });
    await page.goto(`${origin}/app?case=iframe`, { waitUntil: "networkidle" });
    await page.locator(".cf-topbar").waitFor();
    const frame = page.locator("iframe[title='Sandbox fixture']");
    await page.frameLocator("iframe[title='Sandbox fixture']").getByText("Static sandbox content").waitFor();
    const original = await page.evaluate(() => ({
      frame: document.querySelector("iframe").style.cssText,
      parent: document.querySelector("#frame-figure").getAttribute("style"),
      root: document.querySelector("#cf-present-document").getAttribute("style"),
    }));
    const comment = page.getByTestId("comment-btn");
    await comment.click();
    await page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents === "none");
    await frame.evaluate((el) => el.scrollIntoView({ block: "center", behavior: "instant" }));

    // A transformed, internally clipped figure still resolves to its own
    // anchor, not a viewport-sized synthetic cover or a neighboring block.
    for (const width of [1280, 320]) {
      await page.setViewportSize({ width, height: 900 });
      if (await page.getByTestId('notes-expand').isVisible() && await page.getByTestId('notes-dock').getAttribute('data-expanded') === 'true') await page.getByTestId('notes-expand').click();
      await page.locator("#frame-scroll").evaluate((el) => { el.scrollTop = 80; el.scrollIntoView({ block: "center", behavior: "instant" }); });
      const point = await page.locator("#frame-scroll").evaluate((el) => {
        const r = el.getBoundingClientRect();
        return { x: r.left + r.width / 2, y: r.top + 60 };
      });
      assert.equal(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.id, point), "frame-figure");
      await moveOntoFigure(page, point);
      await page.mouse.click(point.x, point.y);
      await page.getByTestId("float-chip").waitFor();
      assert.equal((await page.getByTestId("float-chip").locator(".lab").innerText()).trim(), "Element");
      await page.keyboard.press("Escape");
      await page.getByTestId("float-chip").waitFor({ state: "detached" });
      if (await page.getByTestId('notes-expand').isVisible() && await page.getByTestId('notes-dock').getAttribute('data-expanded') === 'true') await page.getByTestId('notes-expand').click();
    }

    const target = await page.locator("#frame-scroll").evaluate((el) => {
      const r = el.getBoundingClientRect(); return { x: r.left + 20, y: r.top + 50 };
    });
    await page.keyboard.down("Shift");
    await moveOntoFigure(page, target);
    await page.mouse.down();
    await page.mouse.move(target.x + 50, target.y + 50, { steps: 5 });
    await page.mouse.up();
    await page.keyboard.up("Shift");
    await page.getByTestId("float-chip").waitFor();
    assert.equal((await page.getByTestId("float-chip").locator(".lab").innerText()).trim(), "Area");
    await page.keyboard.press("Escape");
    await page.getByTestId("float-chip").waitFor({ state: "detached" });
    if (await page.getByTestId('notes-expand').isVisible() && await page.getByTestId('notes-dock').getAttribute('data-expanded') === 'true') await page.getByTestId('notes-expand').click();
    await moveOntoFigure(page, target);
    await page.mouse.click(target.x, target.y);
    await page.getByTestId("float-comment").click();
    await page.getByTestId("composer-text").fill("Review the embedded figure.");
    await page.getByTestId("composer-save").click();
    // At phone width a saved note leaves the notes sheet expanded, with Submit.
    await page.locator("#cf-feedback-panel[data-open='true'][data-expanded='true']").waitFor();
    await page.getByLabel("Verdict").selectOption("approve_with_notes");
    await page.getByTestId("submit-all").click();
    await page.getByTestId("review-sent").waitFor();
    assert.equal(reviews.length, 1);
    assert.equal(reviews[0].notes[0].block_id, "frame-block");
    assert.equal(reviews[0].notes[0].element_selector.tag_name, "figure");
    assert.equal(reviews[0].notes[0].element_selector.element_path, "div:nth-of-type(1) > figure:nth-of-type(1)");

    // Comment stays on after a send (the sent card is in the notes panel);
    // leaving it restores iframe interaction and styles.
    await page.getByTestId("comment-leave").click();
    await page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents === "auto");
    assert.deepEqual(await page.evaluate(() => ({
      frame: document.querySelector("iframe").style.cssText,
      parent: document.querySelector("#frame-figure").getAttribute("style"),
      root: document.querySelector("#cf-present-document").getAttribute("style"),
    })), original);
    assert.equal(await page.locator("[data-cf-comment-cover], [data-cf-comment-cover-layer]").count(), 0);
    const point = await page.locator("#frame-scroll").evaluate((el) => {
      const r = el.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + 60 };
    });
    assert.equal(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.tagName, point), "IFRAME");

    // Plain values and absent declarations retain their priority on cleanup.
    await frame.evaluate((el) => el.style.setProperty("pointer-events", "auto"));
    await page.keyboard.press("c");
    await page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents === "none");
    await page.keyboard.press("c");
    await page.waitForFunction(() => document.querySelector("iframe").style.getPropertyValue("pointer-events") === "auto");
    assert.equal(await frame.evaluate((el) => el.style.getPropertyPriority("pointer-events")), "");
    await frame.evaluate((el) => el.style.removeProperty("pointer-events"));
    for (let i = 0; i < 2; i++) {
      await page.keyboard.press("c");
      await page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents === "none");
      await page.keyboard.press("c");
      await page.waitForFunction(() => document.querySelector("iframe").style.getPropertyValue("pointer-events") === "");
    }
    await assertNoPolicyViolations(page, "iframe comments");
    process.stdout.write("cf-present iframe comment checks passed: figure targeting, clipping, transforms, reflow, and reversible cleanup\n");
  } finally {
    await context.close();
  }
}
