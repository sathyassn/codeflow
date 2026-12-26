// The address of the program itself, and a check for the page that loads look/cf-ui.js.
// That script decodes the mark of the address (the part after "#") when it starts.
// A mark with a broken percent sign, such as "#50%", makes the call fail, and the script stops before its filters and folds work.
// The script is a copy of the look and is not changed here. A page calls `repairAddressMark()` before the script runs.

let program: string | null = null;

/**
 * Sets the address of the program, for a page that is drawn where no window is, such as on a server. `null` takes it back.
 * In a browser nobody needs to call it: the address of the window is used.
 */
export function setProgramAddress(address: string | null): void {
  program = address;
}

/**
 * The address that a relative link is resolved against: the one that was set, else the address of the window.
 * It is never the base address of the document, which a `<base>` element in the page can point elsewhere. `null` when neither is known.
 */
export function programAddress(): string | null {
  if (program !== null) return program;
  return typeof window === 'undefined' ? null : window.location.href;
}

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
  location: { hash: string; href: string };
  history: { replaceState(data: unknown, unused: string, url: string): void };
}

/**
 * Takes a mark that cannot be decoded out of the address. It adds no entry to the history and loads nothing again.
 * The new address is the full current address without its mark. So a path that starts with two slashes stays a path of this program
 * and is not read as the name of another host.
 * Gives `true` when it changed the address. Without a window, as on a server, it does nothing, and it never throws.
 */
export function repairAddressMark(win: AddressWindow | undefined = typeof window === 'undefined' ? undefined : window): boolean {
  try {
    if (!win || markIsWhole(win.location.hash)) return false;
    const full = win.location.href, at = full.indexOf('#');
    win.history.replaceState(null, '', at < 0 ? full : full.slice(0, at));
    return true;
  } catch {
    // The start of the page goes on with the address as it is.
    return false;
  }
}
