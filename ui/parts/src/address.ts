// A check for the page that loads look/cf-ui.js. That script decodes the mark of the address (the part after "#") when it starts.
// A mark with a broken percent sign, such as "#50%", makes the call fail, and the script stops before its filters and folds work.
// The script is a copy of the look and is not changed here. A page calls `repairAddressMark()` before the script runs.

/** True when the mark of an address can be decoded. An empty mark can. */
export function markIsWhole(hash: string): boolean {
  try {
    decodeURIComponent(hash.replace(/^#/, ''));
    return true;
  } catch {
    return false;
  }
}

interface AddressWindow {
  location: { hash: string; pathname: string; search: string };
  history: { replaceState(data: unknown, unused: string, url: string): void };
}

/**
 * Takes a mark that cannot be decoded out of the address. It adds no entry to the history and loads nothing again.
 * Gives `true` when it changed the address. Without a window, as on a server, it does nothing.
 */
export function repairAddressMark(win: AddressWindow | undefined = typeof window === 'undefined' ? undefined : window): boolean {
  if (!win || markIsWhole(win.location.hash)) return false;
  win.history.replaceState(null, '', win.location.pathname + win.location.search);
  return true;
}
