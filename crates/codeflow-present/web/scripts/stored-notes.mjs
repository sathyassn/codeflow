/**
 * Waits until the notes a page keeps for a reload are exactly `bodies`, or,
 * for null, until it keeps no draft. The page may store its draft after it
 * has drawn the notes, so one read right after the drawing can come too
 * early. The limit only ends a wait for a write that never comes.
 */
export async function storedNotes(page, sessionId, bodies, message, timeout = 60_000) {
  const key = `cf-present-draft:${sessionId}`;
  try {
    await page.waitForFunction(({ key, wanted }) => {
      const stored = JSON.parse(sessionStorage.getItem(key) ?? "null");
      return JSON.stringify(stored && stored.notes.map((note) => note.body)) === wanted;
    }, { key, wanted: JSON.stringify(bodies) }, { timeout });
  } catch (error) {
    const stored = await page.evaluate((key) => sessionStorage.getItem(key), key).catch(() => "(unreadable)");
    throw new Error(`${message}: wanted ${JSON.stringify(bodies)}, stored ${String(stored).slice(0, 400)}`, { cause: error });
  }
}
