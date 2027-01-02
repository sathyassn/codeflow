import assert from "node:assert/strict";
import { assertNoPolicyViolations, recordPolicyViolations } from "./csp-violations.mjs";

/** Ends like `work`, or fails with `message` after `ms`. */
async function within(ms, work, message) {
  let timer;
  try {
    return await Promise.race([work, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(message)), ms); })]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * After Comment mode takes the embedded frame out of hit-testing, the browser
 * can for a short time still send a press at that place into the frame. So the
 * mouse moves to the point first, and the check presses only once the page
 * itself has received that move on the figure. The limit is short, so that a
 * longer fault still fails the check; the page's own clock counts it, so that
 * a slow answer to the check does not.
 */
async function moveOntoFigure(page, { x, y }) {
  let stopped = false;
  let seen;
  const arrive = async () => {
    seen = await page.evaluateHandle((point) => {
      const state = { arrived: false, last: "nothing" };
      state.note = ({ clientX, clientY, target }) => {
        state.last = `(${clientX}, ${clientY}) on ${target.id || target.tagName}`;
        // The browser may report whole pixels for a point between two of them.
        state.arrived = target.closest("#frame-figure") !== null && Math.abs(clientX - point.x) < 1 && Math.abs(clientY - point.y) < 1;
        if (state.arrived) removeEventListener("pointermove", state.note, true);
      };
      addEventListener("pointermove", state.note, true);
      state.since = performance.now();
      return state;
    }, { x, y });
    while (!stopped) {
      await page.mouse.move(x, y);
      if (stopped) return;
      const { arrived, last, waited } = await seen.evaluate((state) => ({ arrived: state.arrived, last: state.last, waited: performance.now() - state.since }));
      if (stopped || arrived) return;
      // A move already under way at two seconds still counts when the page receives it.
      if (waited > 2000) throw new Error(`The page received no pointermove at (${x}, ${y}) with a target in #frame-figure within 2 seconds, so the check did not press. The last one it received: ${last}`);
      await page.mouse.move(x - 1, y);
    }
  };
  const moves = arrive();
  try {
    await within(15_000, moves, "The page stopped answering: moving the mouse onto the figure did not end within 15 seconds, so the check did not press");
  } catch (error) {
    stopped = true;
    const cleanUp = async () => {
      await moves.catch(() => {}); // the step under way ends first
      await seen?.evaluate((state) => removeEventListener("pointermove", state.note, true)).catch(() => {});
      await seen?.dispose();
    };
    await within(2000, cleanUp(), "the cleanup took too long").catch(() => {}); // the first error is the one to report
    throw error;
  }
  // The listener is already gone, so the press waits for nothing here.
  seen.dispose().catch(() => {});
}

/**
 * A reviewer whose pointer already stands over the figure turns Comment mode
 * on and presses once, with no move before the press. The press opens the
 * comment chip for the figure; a press that the embedded frame receives
 * instead fails the check. Comment mode is off at the start and at the end.
 *
 * Comment mode moves the page (at 1280 pixels the notes panel narrows it), so
 * the point is taken where the frame lies both before and after the move:
 * otherwise the pointer rests over other text once Comment starts, and the
 * press never tests the frame.
 */
async function firstPressWithoutMove(page, comment) {
  // The visible part of the frame, in the viewport.
  const frameBox = () => page.evaluate(() => {
    const frame = document.querySelector("iframe").getBoundingClientRect();
    const clip = document.querySelector("#frame-scroll").getBoundingClientRect();
    return {
      left: Math.max(frame.left, clip.left, 0), right: Math.min(frame.right, clip.right, innerWidth),
      top: Math.max(frame.top, clip.top, 0), bottom: Math.min(frame.bottom, clip.bottom, innerHeight),
    };
  });
  const frameOff = () => page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents === "none");
  const frameOn = () => page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents !== "none");
  for (const width of [1280, 320]) {
    await page.setViewportSize({ width, height: 900 });
    await page.locator("#frame-scroll").evaluate((el) => { el.scrollTop = 80; el.scrollIntoView({ block: "center", behavior: "instant" }); });
    // Where the frame lies with Comment mode on, then off again. The C key
    // leaves the pointer where it is and changes nothing else.
    await page.evaluate(() => document.activeElement?.blur());
    await page.keyboard.press("c");
    await frameOff();
    const on = await frameBox();
    await page.keyboard.press("c");
    await frameOn();
    const off = await frameBox();
    const both = { left: Math.max(on.left, off.left) + 4, right: Math.min(on.right, off.right) - 4, top: Math.max(on.top, off.top) + 4, bottom: Math.min(on.bottom, off.bottom) - 4 };
    if (both.left >= both.right || both.top >= both.bottom) {
      throw new Error(`At ${width} pixels, no point lies over the frame both with Comment mode off and on, so the first press cannot test the frame. Visible frame with Comment off: ${JSON.stringify(off)}; on: ${JSON.stringify(on)}`);
    }
    const point = { x: Math.round((both.left + both.right) / 2), y: Math.round((both.top + both.bottom) / 2) };
    assert.equal(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.tagName, point), "IFRAME", `At ${width} pixels, the press point (${point.x}, ${point.y}) is not over the frame with Comment mode off`);
    // The pointer comes to rest over the figure while Comment mode is off.
    await page.mouse.move(point.x, point.y);
    // What the page saw, for the error text: a red run names its cause. The
    // look comes before Comment mode starts, so nothing stands between the
    // frame leaving hit-testing and the press.
    const before = await page.evaluate((p) => {
      const seen = { downs: [], ups: [] };
      window.__cfFirstPress = seen;
      addEventListener("pointerdown", (event) => {
        const t = event.target;
        seen.downs.push(`(${event.clientX}, ${event.clientY}) on ${t?.id || t?.tagName}`);
      }, { capture: true });
      addEventListener("pointerup", (event) => {
        const t = event.target;
        seen.ups.push(`(${event.clientX}, ${event.clientY}) on ${t?.id || t?.tagName}`);
      }, { capture: true });
      addEventListener("blur", () => { seen.blurred = document.activeElement?.tagName ?? "none"; }, { once: true });
      const at = document.elementFromPoint(p.x, p.y);
      return `${at?.id || at?.tagName || "nothing"} (pointer-events ${at ? getComputedStyle(at).pointerEvents : "none"})`;
    }, point);
    // The key, unlike a click on the button, leaves the pointer where it is.
    await comment.focus();
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => getComputedStyle(document.querySelector("iframe")).pointerEvents === "none");
    // A hand holds a press for tens of milliseconds. Released within 2 ms of
    // the press, the release could still go into the frame, which no hand does.
    await page.mouse.down();
    await new Promise((resolve) => { setTimeout(resolve, 80); });
    await page.mouse.up();
    const chip = page.getByTestId("float-chip");
    await chip.waitFor({ timeout: 60_000 }).catch(async () => {
      const after = await page.evaluate((p) => {
        const frame = document.querySelector("iframe");
        const box = frame.getBoundingClientRect();
        const at = document.elementFromPoint(p.x, p.y);
        const chips = [...document.querySelectorAll("[data-testid='float-chip']")].map((el) => {
          const r = el.getBoundingClientRect();
          return `${getComputedStyle(el).visibility} ${getComputedStyle(el).display} at (${Math.round(r.left)}, ${Math.round(r.top)}) ${Math.round(r.width)}x${Math.round(r.height)}`;
        });
        const seen = window.__cfFirstPress ?? { downs: [], ups: [] };
        return [
          `element at the point now: ${at?.id || at?.tagName || "nothing"}`,
          `frame pointer-events ${getComputedStyle(frame).pointerEvents}, box (${Math.round(box.left)}, ${Math.round(box.top)}) ${Math.round(box.width)}x${Math.round(box.height)}`,
          `pointerdown received by the page: ${seen.downs.length ? seen.downs.join("; ") : "none"}`,
          `pointerup received by the page: ${seen.ups.length ? seen.ups.join("; ") : "none"}`,
          `window blur: ${seen.blurred ? `yes, active element then ${seen.blurred}` : "no"}`,
          `active element: ${document.activeElement?.id || document.activeElement?.tagName || "none"}`,
          `chips in the page: ${chips.length ? chips.join("; ") : "none"}`,
        ].join("; ");
      }, point).catch((error) => `the page did not answer: ${error.message}`);
      throw new Error(`At ${width} pixels, the first press after Comment mode started, with the pointer already over the figure and no move before it, opened no comment chip: the first click was lost. Press at (${point.x}, ${point.y}); element there before Comment mode: ${before}; ${after}`);
    });
    assert.equal((await chip.locator(".lab").innerText()).trim(), "Element");
    // The chip belongs to the figure that holds the frame, and the point
    // still lies over that figure with Comment mode on (checked after the
    // press, so nothing came between Comment starting and the press).
    // The figure has no text and no label of its own, so its capture is
    // named "Unnamed part of Embedded view" (selection.ts resolveFrom); in
    // this block the heading is named "Embedded view", and the scroll box,
    // being no target, resolves to the block, also "Embedded view".
    const figureName = "Unnamed part of Embedded view";
    const press = await page.evaluate((p) => {
      const seen = window.__cfFirstPress;
      return {
        quote: document.querySelector("[data-testid='float-chip'] .q")?.textContent?.trim() ?? "nothing",
        status: document.querySelector(".cf-status")?.textContent?.trim() ?? "nothing",
        under: document.elementFromPoint(p.x, p.y)?.closest("#frame-figure")?.id ?? "nothing",
        way: seen.downs.length ? `as a pointerdown at ${seen.downs[0]}` : `only as the window blur, with ${seen.blurred ?? "no"} active`,
      };
    }, point);
    assert.equal(press.quote, figureName, `At ${width} pixels, the first press opened a chip for "${press.quote}", not for the figure that holds the frame; it reached the page ${press.way}`);
    assert.equal(press.status, `Captured: Element: ${figureName}`, `At ${width} pixels, the status names "${press.status}", not the figure that holds the frame`);
    assert.equal(press.under, "frame-figure", `At ${width} pixels, the press point (${point.x}, ${point.y}) is not over the figure with Comment mode on`);
    process.stdout.write(`first press at ${width} pixels, (${point.x}, ${point.y}): pinned the frame's figure; the press reached the page ${press.way}\n`);
    await page.keyboard.press("Escape");
    await chip.waitFor({ state: "detached" });
    // Switch off as a person does. With the notes sheet collapsed at phone
    // width, the button first shows the draft notes; once they show, it says
    // "Done commenting" and a second press ends Comment mode.
    const done = "Done commenting (C or Esc)";
    if (width === 320) {
      assert.equal(await comment.getAttribute("title"), "Show draft notes", "At 320 pixels, with the notes sheet collapsed, the Comment button should offer to show the draft notes");
      await comment.focus();
      await page.keyboard.press("Enter");
      await page.locator("[data-testid='notes-dock'][data-expanded='true']").waitFor();
    }
    assert.equal(await comment.getAttribute("title"), done, `At ${width} pixels, the Comment button should offer to end Comment mode`);
    await comment.focus();
    await page.keyboard.press("Enter");
    await frameOn();
    assert.equal(await comment.getAttribute("aria-pressed"), "false");
  }
  await page.setViewportSize({ width: 1280, height: 900 });
}

/** Exercise native hit-testing, rather than a programmatic annotation click. */
export async function checkIframeComments(browser, origin) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  context.setDefaultTimeout(60_000);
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
    await firstPressWithoutMove(page, comment);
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
