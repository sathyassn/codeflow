// The reviewer's unsent draft, kept by the service with the session (A1).
//
// The page saves each change after a short pause, and at once when the
// window is hidden. The service keeps the draft in the session's private
// folder, so it outlives the window, `present close`, the end of the owning
// process and an idle close; the same review shows it again when opened.
//
// One window writes. Loading only reads. A window takes the writing when no
// window writes, or when the reviewer chooses Edit here; never by loading
// while another window still writes. A writer id belongs to one living
// page: each load gets a new one, and none is kept in the tab's storage, so
// a duplicated tab only looks. The writer is heard from every 20 seconds;
// a page that goes says goodbye with its last save, or gives the writing
// up, so the reloaded page writes at once. Every save, review,
// thread change and end of the review names the writer, and the service
// refuses one from any other window: that window turns read-only, its
// words stay on screen and nothing of it is saved, merged or sent. A save
// whose answer was lost is saved again on the version the service names.
// Each save carries the send id of the review about to be sent, so storing
// that review takes the draft away in the same step.

import { REQUEST_HEADER } from "./contracts";

/** The largest draft the service takes, as in `draft::MAX_DRAFT_BYTES`. */
export const MAX_DRAFT_BYTES = 1024 * 1024;
/** A keepalive request may carry at most 64 KiB in every browser. */
const KEEPALIVE_BYTES = 60 * 1024;
const SAVE_DELAY_MS = 300;
const RETRY_DELAY_MS = 5000;
/** How often the writer says it is still there; the service lease is 90 s. */
const HEARTBEAT_MS = 20_000;
/** How many times a save is tried again on the version the service names. */
const STALE_RETRIES = 3;

export type DraftSaveState = "saved" | "saving" | "failed" | "too_large";

export interface StoredDraft<T> {
  readonly version: number;
  readonly draft: T | null;
  /** The id that makes this window the one that writes; `null` when another window writes. */
  readonly writer: string | null;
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

let activeWriter: string | null = null;

/** The writer id of this window, which every changing call names. */
export function currentWriter(): string | null {
  return activeWriter;
}

/**
 * Brief waits when `/app/api/draft/load` reports another writer: on a same-tab
 * reload the unloading page's `pagehide` keepalive release or goodbye save
 * races with the new page's load over loopback. A genuine other window stays
 * alive across both retries and remains the writer.
 */
const RELOAD_CLAIM_WAITS_MS = [150, 350] as const;

/**
 * Loads the draft the service holds. The window writes when no window
 * writes and its claim works; otherwise it gets the draft with no writer
 * and shows it read-only. A load or claim that takes over 5 seconds takes
 * nothing.
 */
export async function loadServiceDraft<T>(): Promise<DraftLoad<T>> {
  let attempt = 0;
  for (;;) {
    const loaded = await timed<{ version?: unknown; draft?: unknown; free?: unknown }>("/app/api/draft/load", {});
    if (loaded.state !== "ok") return loaded.state === "absent" ? { state: "absent" } : { state: "failed" };
    const body = loaded.body;
    if (typeof body.version !== "number") return { state: "failed" };
    const draft = (body.draft ?? null) as T | null;
    if (body.free === true) {
      const claimed = await claimServiceDraft<T>(false);
      if (claimed.state === "loaded") return claimed;
    }
    const wait = RELOAD_CLAIM_WAITS_MS[attempt];
    attempt += 1;
    if (wait === undefined) {
      activeWriter = null;
      return { state: "loaded", stored: { version: body.version, draft, writer: null } };
    }
    await new Promise<void>((resolve) => { window.setTimeout(resolve, wait); });
  }
}

/**
 * Takes the writing: an opening window only while no window writes, and
 * Edit here (`force`) always. Answers the draft as it is now.
 */
export async function claimServiceDraft<T>(force: boolean): Promise<DraftLoad<T>> {
  const claimed = await timed<{ version?: unknown; draft?: unknown; writer?: unknown }>("/app/api/draft/claim", { force });
  if (claimed.state !== "ok") return { state: "failed" };
  const body = claimed.body;
  if (typeof body.version !== "number" || typeof body.writer !== "string") return { state: "failed" };
  activeWriter = body.writer;
  return { state: "loaded", stored: { version: body.version, draft: (body.draft ?? null) as T | null, writer: body.writer } };
}

async function timed<B>(path: string, payload: unknown): Promise<{ readonly state: "ok"; readonly body: B } | { readonly state: "absent" | "failed" }> {
  const abort = new AbortController();
  const timer = window.setTimeout(() => abort.abort(), LOAD_TIMEOUT_MS);
  try {
    const response = await fetch(path, { ...request(payload), signal: abort.signal });
    if (response.status === 404) return { state: "absent" };
    if (!response.ok) return { state: "failed" };
    return { state: "ok", body: await response.json() as B };
  } catch {
    return { state: "failed" };
  } finally {
    window.clearTimeout(timer);
  }
}

/** How long the page waits before it tries a failed load again. */
export const LOAD_RETRY_MS = 5000;

type SaveResult = "saved" | "again" | "stopped";

/**
 * Saves the newest draft after a pause, one request at a time, while this
 * window writes. `sendIdOf` names the review a draft is about to send;
 * `onAlreadySent` hears that the service had stored that review already;
 * `onState` hears whether everything typed is saved; `onOtherWindow` hears
 * once that another window writes now.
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
    private readonly sendIdOf: (draft: T | null) => string | null,
    private readonly onState: (state: DraftSaveState) => void,
    private readonly onOtherWindow: () => void,
    private readonly onAlreadySent: () => void,
    readOnly = false,
  ) {
    this.savedVersion = stored?.version ?? 0;
    this.writer = stored?.writer ?? null;
    this.others = readOnly;
    window.setInterval(() => { void this.checkWriter(); }, HEARTBEAT_MS);
  }

  /**
   * Takes a draft loaded later with the writing (after a failed first load,
   * or Edit here): this window writes from that version. What it had not
   * saved is no longer saved; the page keeps it aside and shows the loaded
   * draft.
   */
  public claim(stored: StoredDraft<T>): void {
    window.clearTimeout(this.timer);
    this.savedVersion = stored.version;
    this.writer = stored.writer;
    this.wanted = undefined;
    this.others = stored.writer === null;
    this.setState("saved");
  }

  /** Whether another window writes this draft now. */
  public get readOnly(): boolean {
    return this.others;
  }

  /** Saves nothing of this window from now on, as when another window writes. */
  public standAside(): void {
    this.turnReadOnly();
  }

  /** Asks the service whether this window still writes: every 20 seconds, and at the focus. */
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

  /**
   * Records a draft version the service moved to in another step (such as
   * taking a sent draft on `/app/api/reviews`), so the next save starts from
   * it instead of hitting a stale-version 409 Conflict.
   */
  public advanceVersion(version: number): void {
    if (version > this.savedVersion) this.savedVersion = version;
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

  /** Saves at once and waits: before a review is sent, and after. */
  public async flush(): Promise<void> {
    window.clearTimeout(this.timer);
    while (this.inFlight) await this.inFlight;
    if (this.wanted === undefined || this.others || this.writer === null) return;
    const draft = this.wanted;
    this.wanted = undefined;
    const outcome: { result: SaveResult } = { result: "stopped" };
    this.inFlight = (async () => {
      for (let tries = 0; tries <= STALE_RETRIES; tries += 1) {
        outcome.result = await this.save(draft);
        if (outcome.result !== "again") return;
      }
      this.wanted ??= draft;
      this.setState("failed");
    })().finally(() => { this.inFlight = null; });
    await this.inFlight;
    // A change made while this save ran goes next; a failed save waits for its retry.
    if (outcome.result === "saved" && this.wanted !== undefined) await this.flush();
  }

  /** The window is going: send what is left in one request the browser keeps, or give the writing up. */
  public flushOnHide(): void {
    if (this.others || this.writer === null) return;
    if (this.wanted === undefined) {
      // Nothing is left to save: the next window to open writes at once.
      if (this.inFlight === null) keepalive("/app/api/draft/release", JSON.stringify({ writer: this.writer }));
      return;
    }
    // The last save says goodbye: once it is in, the writing is free.
    const body = this.body(this.wanted, true);
    if (new TextEncoder().encode(body).byteLength > KEEPALIVE_BYTES) {
      void this.flush();
      return;
    }
    keepalive("/app/api/draft/save", body);
  }

  private body(draft: T | null, goodbye = false): string {
    const sendId = this.sendIdOf(draft);
    return JSON.stringify({ writer: this.writer, base_version: this.savedVersion, draft, ...(sendId ? { send_id: sendId } : {}), ...(goodbye ? { goodbye: true } : {}) });
  }

  private async save(draft: T | null): Promise<SaveResult> {
    const body = this.body(draft);
    if (new TextEncoder().encode(body).byteLength > MAX_DRAFT_BYTES) {
      this.wanted ??= draft;
      this.setState("too_large");
      return "stopped";
    }
    let response: Response;
    try {
      response = await fetch("/app/api/draft/save", { ...request(null), body });
    } catch {
      this.wanted ??= draft;
      this.setState("failed");
      return "stopped";
    }
    if (response.status === 409) {
      const answer = await response.json().catch(() => null) as { state?: unknown; version?: unknown } | null;
      // This window's earlier save arrived and its answer was lost: save
      // again on the version the service names (5).
      if (answer?.state === "stale" && typeof answer.version === "number") {
        this.savedVersion = answer.version;
        return "again";
      }
      // Another window writes now: these words stay unsaved, on screen.
      this.wanted ??= draft;
      this.turnReadOnly();
      return "stopped";
    }
    if (!response.ok) {
      this.wanted ??= draft;
      this.setState(response.status === 413 || response.status === 422 ? "too_large" : "failed");
      return "stopped";
    }
    const saved = await response.json().catch(() => null) as { version?: number; state?: string } | null;
    if (typeof saved?.version === "number") this.savedVersion = saved.version;
    // The review these words were about to send is stored: the service kept
    // none of them, and the page clears them as sent (4).
    if (saved?.state === "already_sent") this.onAlreadySent();
    this.setState(this.wanted === undefined ? "saved" : "saving");
    return "saved";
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

function keepalive(path: string, body: string): void {
  try {
    void fetch(path, { ...request(null), body, keepalive: true }).catch(() => undefined);
  } catch {
    // The browser refused the request: the prompt before closing covers it.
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
