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
/** Keepalive requests are capped at 60 KiB of the whole request body. */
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
/** How often a read-only window asks whether the other writer is gone. */
export const READ_ONLY_RETRY_MS = 5000;
/** Bounded retries covering the 90-second writer lease plus margin. */
export const READ_ONLY_MAX_RETRIES = 20;

/**
 * One UUID v4 per living page, kept in memory only so a duplicated tab or
 * reloaded page always gets its own id. Sending it on `/app/api/draft/load`
 * and `/app/api/draft/claim` makes a repeated claim from the same page
 * idempotent when an earlier claim aborted after 5 s but completed on disk.
 */
const PAGE_WRITER_ID = crypto.randomUUID();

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
 * writes (or this page already holds the writer) and its claim works;
 * otherwise it gets the draft with no writer and shows it read-only. A load
 * or claim that takes over 5 seconds fails promptly so the page can start
 * and retry with the same page writer id.
 */
export async function loadServiceDraft<T>(): Promise<DraftLoad<T>> {
  let attempt = 0;
  for (;;) {
    const loaded = await timed<{ version?: unknown; draft?: unknown; free?: unknown }>("/app/api/draft/load", { writer: PAGE_WRITER_ID });
    if (loaded.state !== "ok") return loaded.state === "absent" ? { state: "absent" } : { state: "failed" };
    const body = loaded.body;
    if (typeof body.version !== "number") return { state: "failed" };
    const draft = (body.draft ?? null) as T | null;
    if (body.free === true) {
      const claimed = await claimWithStatus<T>(false);
      if (claimed.state === "loaded") return { state: "loaded", stored: claimed.stored };
      if (claimed.state === "failed") return { state: "failed" };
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
 * Non-mutating draft check for calm read-only recovery: returns 200 OK even
 * while another window writes (so polling logs no 409 console errors).
 */
export async function probeServiceDraft<T>(): Promise<
  | { readonly state: "ok"; readonly version: number; readonly draft: T | null; readonly free: boolean }
  | { readonly state: "absent" | "failed" }
> {
  const loaded = await timed<{ version?: unknown; draft?: unknown; free?: unknown }>("/app/api/draft/load", { writer: PAGE_WRITER_ID });
  if (loaded.state !== "ok") return loaded.state === "absent" ? { state: "absent" } : { state: "failed" };
  const body = loaded.body;
  if (typeof body.version !== "number") return { state: "failed" };
  return { state: "ok", version: body.version, draft: (body.draft ?? null) as T | null, free: body.free === true };
}

/**
 * Takes the writing: an opening window only while no window writes (or it
 * already holds this page's writer id), and Edit here (`force`) always.
 * Answers the draft as it is now.
 */
export async function claimServiceDraft<T>(force: boolean): Promise<DraftLoad<T>> {
  const claimed = await claimWithStatus<T>(force);
  return claimed.state === "loaded" ? { state: "loaded", stored: claimed.stored } : { state: "failed" };
}

/** Releases a claimed writer id if a background recovery steps back. */
export async function releaseServiceDraft(writer: string): Promise<void> {
  if (activeWriter === writer) activeWriter = null;
  try {
    await fetch("/app/api/draft/release", request({ writer }));
  } catch {
    // Best-effort release; the lease still expires on its own.
  }
}

async function claimWithStatus<T>(force: boolean): Promise<
  | { readonly state: "loaded"; readonly stored: StoredDraft<T> }
  | { readonly state: "conflict" | "failed" }
> {
  const claimed = await timed<{ version?: unknown; draft?: unknown; writer?: unknown }>("/app/api/draft/claim", { force, writer: PAGE_WRITER_ID });
  if (claimed.state === "conflict") return { state: "conflict" };
  if (claimed.state !== "ok") return { state: "failed" };
  const body = claimed.body;
  if (typeof body.version !== "number" || typeof body.writer !== "string") return { state: "failed" };
  activeWriter = body.writer;
  return { state: "loaded", stored: { version: body.version, draft: (body.draft ?? null) as T | null, writer: body.writer } };
}

async function timed<B>(path: string, payload: unknown): Promise<{ readonly state: "ok"; readonly body: B } | { readonly state: "absent" | "conflict" | "failed" }> {
  const abort = new AbortController();
  const timer = window.setTimeout(() => abort.abort(), LOAD_TIMEOUT_MS);
  try {
    const response = await fetch(path, { ...request(payload), signal: abort.signal });
    if (response.status === 404) return { state: "absent" };
    if (response.status === 409) return { state: "conflict" };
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
 * `onAlreadySent` hears which draft the service had stored as a review
 * already, and schedules what the page still holds beside it;
 * `onState` hears whether everything typed is saved; `onOtherWindow` hears
 * once that another window writes now.
 */
export class DraftSync<T> {
  private savedVersion: number;
  private writer: string | null;
  private wanted: T | null | undefined;
  private inFlightDraft: T | null | undefined;
  private timer = 0;
  private inFlight: Promise<void> | null = null;
  private current: DraftSaveState = "saved";
  private others = false;

  public constructor(
    stored: StoredDraft<T> | null,
    private readonly sendIdOf: (draft: T | null) => string | null,
    private readonly onState: (state: DraftSaveState) => void,
    private readonly onOtherWindow: () => void,
    private readonly onAlreadySent: (sent: T) => void,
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
    this.inFlightDraft = undefined;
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
    this.inFlightDraft = draft;
    const outcome: { result: SaveResult } = { result: "stopped" };
    this.inFlight = (async () => {
      for (let tries = 0; tries <= STALE_RETRIES; tries += 1) {
        outcome.result = await this.save(draft);
        if (outcome.result !== "again") return;
      }
      this.wanted ??= draft;
      this.setState("failed");
    })().finally(() => {
      this.inFlight = null;
      this.inFlightDraft = undefined;
    });
    await this.inFlight;
    // A change made while this save ran goes next; a failed save waits for its retry.
    if (outcome.result === "saved" && this.wanted !== undefined) await this.flush();
  }

  /**
   * The window is hiding or closing: send one goodbye carrying the newest
   * full draft state and release in a single atomic service step, including
   * while an earlier save is still in flight.
   *
   * Limits that cannot be overcome in the browser: a goodbye payload above
   * the 60 KiB whole-request limit for keepalive requests (drafts with large
   * pictures) cannot be sent with keepalive across page close, and a disk
   * refusing the write at close cannot be recovered once the tab is gone.
   */
  public flushOnHide(): void {
    if (this.others || this.writer === null) return;
    const pending = this.wanted !== undefined ? this.wanted : this.inFlightDraft;
    if (pending === undefined) {
      // Nothing is unsaved or in flight: release with a tiny keepalive so a
      // reload or next window writes at once even when the saved draft holds pictures.
      keepalive("/app/api/draft/release", JSON.stringify({ writer: this.writer }));
      return;
    }
    // One atomic goodbye saves the newest full state and releases the writer,
    // even if an earlier in-flight save of this writer lands first.
    const body = this.body(pending, true);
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
    // none of them, and the page clears them as sent (4). A draft that waits
    // to be saved can still hold them, so the page replaces it.
    if (saved?.state === "already_sent") this.onAlreadySent(draft!);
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
