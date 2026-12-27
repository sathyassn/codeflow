// The reviewer's unsent draft, kept by the service with the session (A1).
//
// The page saves each change after a short pause, and at once when the
// window is hidden. The service keeps the draft in the session's private
// folder, so it outlives the window, `present close`, the end of the owning
// process and an idle close; the same review shows it again when opened.
// One window writes: the window that opened the review last. Loading the
// draft makes a window the writer, and every save names its writer and the
// version it was based on. The service refuses a save from any other window,
// and that window turns read-only: its words stay on screen and nothing of
// it is saved, merged or sent until the reviewer chooses Edit here.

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
  /** The id that makes this window the one that writes. */
  readonly writer: string;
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

/**
 * Loads the draft the service holds and makes this window the one that
 * writes it; a load that takes over 5 seconds counts as failed.
 */
export async function loadServiceDraft<T>(): Promise<DraftLoad<T>> {
  const abort = new AbortController();
  const timer = window.setTimeout(() => abort.abort(), LOAD_TIMEOUT_MS);
  try {
    const response = await fetch("/app/api/draft/load", { ...request({}), signal: abort.signal });
    if (response.status === 404) return { state: "absent" };
    if (!response.ok) return { state: "failed" };
    const body = await response.json() as { version?: unknown; draft?: unknown; writer?: unknown };
    if (typeof body.version !== "number" || typeof body.writer !== "string") return { state: "failed" };
    return { state: "loaded", stored: { version: body.version, draft: (body.draft ?? null) as T | null, writer: body.writer } };
  } catch {
    return { state: "failed" };
  } finally {
    window.clearTimeout(timer);
  }
}

/** How long the page waits before it tries a failed load again. */
export const LOAD_RETRY_MS = 5000;

/**
 * Saves the newest draft after a pause, one request at a time, while this
 * window writes. `onState` hears whether everything typed is saved;
 * `onOtherWindow` hears once that another window writes now.
 */
export class DraftSync<T> {
  private savedVersion: number;
  private writer: string | null;
  private wanted: T | null | undefined;
  private timer = 0;
  private inFlight: Promise<void> | null = null;
  private current: DraftSaveState = "saved";
  private others = false;

  public constructor(
    stored: StoredDraft<T> | null,
    private readonly onState: (state: DraftSaveState) => void,
    private readonly onOtherWindow: () => void,
    readOnly = false,
  ) {
    this.savedVersion = stored?.version ?? 0;
    this.writer = stored?.writer ?? null;
    this.others = readOnly;
  }

  /**
   * Takes a draft loaded later (after a failed first load, or Edit here):
   * this window writes again, from that version. What this window had not
   * saved is dropped; the page shows the loaded draft.
   */
  public claim(stored: StoredDraft<T>): void {
    window.clearTimeout(this.timer);
    this.savedVersion = stored.version;
    this.writer = stored.writer;
    this.wanted = undefined;
    this.others = false;
    this.setState("saved");
  }

  /** Whether another window writes this draft now. */
  public get readOnly(): boolean {
    return this.others;
  }

  /**
   * Saves nothing of this window from now on, as when another window
   * writes: used when a late load finds words both here and in the service.
   */
  public standAside(): void {
    this.turnReadOnly();
  }

  /** Asks the service whether this window still writes, as it gets the focus. */
  public async checkWriter(): Promise<void> {
    if (this.writer === null || this.others) return;
    try {
      const response = await fetch("/app/api/draft/writer", request({ writer: this.writer }));
      if (!response.ok) return;
      const body = await response.json() as { writing?: unknown };
      if (body.writing === false) this.turnReadOnly();
    } catch {
      // The service did not answer: the next save asks again.
    }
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
    // A read-only window keeps its words on screen and saves none of them.
    if (this.others) return;
    this.setState("saving");
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => { void this.flush(); }, SAVE_DELAY_MS);
  }

  /** Saves at once, for example after a review was sent. */
  public async flush(): Promise<void> {
    window.clearTimeout(this.timer);
    while (this.inFlight) await this.inFlight;
    if (this.wanted === undefined || this.others || this.writer === null) return;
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
    if (this.wanted === undefined || this.others || this.writer === null) return;
    const body = JSON.stringify({ writer: this.writer, base_version: this.savedVersion, draft: this.wanted });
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

  private async save(draft: T | null): Promise<boolean> {
    const body = JSON.stringify({ writer: this.writer, base_version: this.savedVersion, draft });
    if (new TextEncoder().encode(body).byteLength > MAX_DRAFT_BYTES) {
      this.wanted ??= draft;
      this.setState("too_large");
      return false;
    }
    let response: Response;
    try {
      response = await fetch("/app/api/draft/save", { ...request(null), body });
    } catch {
      this.wanted ??= draft;
      this.setState("failed");
      return false;
    }
    if (response.status === 409) {
      // Another window writes now: these words stay unsaved, on screen.
      this.wanted ??= draft;
      this.turnReadOnly();
      return false;
    }
    if (!response.ok) {
      this.wanted ??= draft;
      this.setState(response.status === 413 || response.status === 422 ? "too_large" : "failed");
      return false;
    }
    const saved = await response.json().catch(() => null) as { version?: number } | null;
    if (typeof saved?.version === "number") this.savedVersion = saved.version;
    this.setState(this.wanted === undefined ? "saved" : "saving");
    return true;
  }

  private turnReadOnly(): void {
    window.clearTimeout(this.timer);
    if (this.others) return;
    this.others = true;
    this.onOtherWindow();
  }

  private setState(state: DraftSaveState): void {
    // A failed save tries again by itself after a while, as well as with
    // the next change: a full disk can free up while the page waits.
    if (state === "failed" && !this.others) {
      window.clearTimeout(this.timer);
      this.timer = window.setTimeout(() => { void this.flush(); }, RETRY_DELAY_MS);
    }
    if (state === this.current) return;
    this.current = state;
    this.onState(state);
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
