// The reviewer's unsent draft, kept by the service with the session (A1).
//
// The page saves each change after a short pause, and at once when the
// window is hidden. The service keeps the draft in the session's private
// folder, so it outlives the window, `present close`, the end of the owning
// process and an idle close; the same review shows it again when opened.
// Every save names the version it was based on: a save on an older version
// comes back with the draft another window saved, and the page merges the
// two and says so, so no window replaces another's work without a word.

import { REQUEST_HEADER } from "./contracts";

/** The largest draft the service takes, as in `draft::MAX_DRAFT_BYTES`. */
export const MAX_DRAFT_BYTES = 1024 * 1024;
/** A keepalive request may carry at most 64 KiB in every browser. */
const KEEPALIVE_BYTES = 60 * 1024;
const SAVE_DELAY_MS = 300;
const RETRY_DELAY_MS = 5000;

export type DraftSaveState = "saved" | "saving" | "failed" | "too_large";

export interface StoredDraft<T> {
  readonly version: number;
  readonly draft: T | null;
}

/**
 * What loading the draft found: the draft, a service that keeps no drafts
 * (it has no such route), or a load that failed and is to be tried again.
 */
export type DraftLoad<T> =
  | { readonly state: "loaded"; readonly stored: StoredDraft<T> }
  | { readonly state: "absent" }
  | { readonly state: "failed" };

/** How long a load may take before the page goes on without it (P1). */
export const LOAD_TIMEOUT_MS = 5000;

/** Loads the draft the service holds; a load that takes over 5 seconds counts as failed. */
export async function loadServiceDraft<T>(): Promise<DraftLoad<T>> {
  const abort = new AbortController();
  const timer = window.setTimeout(() => abort.abort(), LOAD_TIMEOUT_MS);
  try {
    const response = await fetch("/app/api/draft/load", { ...request({}), signal: abort.signal });
    if (response.status === 404) return { state: "absent" };
    if (!response.ok) return { state: "failed" };
    const body = await response.json() as { version?: unknown; draft?: unknown };
    if (typeof body.version !== "number") return { state: "failed" };
    return { state: "loaded", stored: { version: body.version, draft: (body.draft ?? null) as T | null } };
  } catch {
    return { state: "failed" };
  } finally {
    window.clearTimeout(timer);
  }
}

/** How long the page waits before it tries a failed load again. */
export const LOAD_RETRY_MS = 5000;

/**
 * Saves the newest draft after a pause, one request at a time. `merge` takes
 * the draft another window saved and the draft of this page, and returns the
 * one to save; `onState` hears whether everything typed is saved.
 */
export class DraftSync<T> {
  private savedVersion: number;
  private wanted: T | null | undefined;
  private timer = 0;
  private inFlight: Promise<void> | null = null;
  private current: DraftSaveState = "saved";

  public constructor(
    version: number,
    private readonly merge: (theirs: T | null, ours: T | null) => T | null,
    private readonly onState: (state: DraftSaveState, conflict: boolean) => void,
  ) {
    this.savedVersion = version;
  }

  /** Takes the version of a draft loaded late, after a failed first load. */
  public rebase(version: number): void {
    this.savedVersion = version;
  }

  /** The service version this page last saved or saw. */
  public get version(): number {
    return this.savedVersion;
  }

  public get state(): DraftSaveState {
    return this.current;
  }

  /** Whether something typed is not yet in the service. */
  public get unsaved(): boolean {
    return this.wanted !== undefined || this.inFlight !== null || this.current !== "saved";
  }

  public schedule(draft: T | null): void {
    this.wanted = draft;
    this.setState("saving", false);
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => { void this.flush(); }, SAVE_DELAY_MS);
  }

  /** Saves at once, for example after a review was sent. */
  public async flush(): Promise<void> {
    window.clearTimeout(this.timer);
    while (this.inFlight) await this.inFlight;
    if (this.wanted === undefined) return;
    const draft = this.wanted;
    this.wanted = undefined;
    let saved = false;
    this.inFlight = this.save(draft).then((ok) => { saved = ok; }).finally(() => { this.inFlight = null; });
    await this.inFlight;
    // A change made while this save ran goes next; a failed save waits for its retry.
    if (saved && this.wanted !== undefined) await this.flush();
  }

  /** The window is going: send what is left in one request the browser keeps. */
  public flushOnHide(): void {
    if (this.wanted === undefined) return;
    const body = JSON.stringify({ base_version: this.savedVersion, draft: this.wanted });
    if (new TextEncoder().encode(body).byteLength > KEEPALIVE_BYTES) {
      void this.flush();
      return;
    }
    try {
      void fetch("/app/api/draft/save", { ...request(null), body, keepalive: true }).catch(() => undefined);
    } catch {
      // The browser refused the request: the prompt before closing covers it.
    }
  }

  private async save(draft: T | null, conflict = false): Promise<boolean> {
    const body = JSON.stringify({ base_version: this.savedVersion, draft });
    if (new TextEncoder().encode(body).byteLength > MAX_DRAFT_BYTES) {
      this.setState("too_large", conflict);
      return false;
    }
    let response: Response;
    try {
      response = await fetch("/app/api/draft/save", { ...request(null), body });
    } catch {
      this.wanted ??= draft;
      this.setState("failed", conflict);
      return false;
    }
    if (response.status === 409) {
      const theirs = await response.json().catch(() => null) as { version?: number; draft?: T | null } | null;
      if (!theirs || typeof theirs.version !== "number") {
        this.wanted ??= draft;
        this.setState("failed", conflict);
        return false;
      }
      this.savedVersion = theirs.version;
      // A newer change of this page goes on top of the merge.
      const merged = this.merge(theirs.draft ?? null, this.wanted ?? draft);
      this.wanted = undefined;
      return this.save(merged, true);
    }
    if (!response.ok) {
      this.wanted ??= draft;
      this.setState(response.status === 413 || response.status === 422 ? "too_large" : "failed", conflict);
      return false;
    }
    const saved = await response.json().catch(() => null) as { version?: number } | null;
    if (typeof saved?.version === "number") this.savedVersion = saved.version;
    this.setState(this.wanted === undefined ? "saved" : "saving", conflict);
    return true;
  }

  private setState(state: DraftSaveState, conflict: boolean): void {
    // A failed save tries again by itself after a while, as well as with
    // the next change: a full disk can free up while the page waits.
    if (state === "failed") {
      window.clearTimeout(this.timer);
      this.timer = window.setTimeout(() => { void this.flush(); }, RETRY_DELAY_MS);
    }
    if (state === this.current && !conflict) return;
    this.current = state;
    this.onState(state, conflict);
  }
}

function request(body: unknown): RequestInit {
  return {
    method: "POST",
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    headers: { "Content-Type": "application/json", [REQUEST_HEADER]: "1" },
    ...(body === null ? {} : { body: JSON.stringify(body) }),
  };
}
