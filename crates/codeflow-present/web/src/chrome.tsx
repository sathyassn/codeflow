import { runtime } from "./tokens.ts";
import { settings } from "./tokens.ts";
/**
 * Present review chrome — utility presentation system Comment SM + craft.
 * Rust owns #cf-present-document; this Preact tree owns chrome only (ADR-0049).
 * Feedback still posts /app/api/reviews for harness-agnostic delivery.
 */
import { createPortal } from "preact/compat";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type {
  AppearanceMode,
  ChromeConfig,
  FeedbackKind,
  PendingFeedback,
  ReviewRequest,
  ReviewResponse,
  ReviewVerdict,
  SessionEvent,
  TypeScale,
  Typeface,
  UtilityTheme,
} from "./contracts";
import { parseServiceError } from "./contracts";
import type { EntitySelector } from "./contracts";
import { ThreadRail, THREAD_EVENT, verdictWords } from "./threads";
import { followSessionEvents } from "./events";
import { ANSWER_STATE_EVENT, FORM_ANSWERS_EVENT, FORM_DRAFT_EVENT, SESSION_EVENT, changedFormAnswers, formDrafts, formsTouched, hasForm, restoreFormDrafts, sendingFormAnswers, unsentFormAnswers, waitForFormSends, type FormDraft, type AnswerStateDetail, type FormAnswersDetail, type SessionEventDetail } from "./forms";
import { isOtherWindow, postJson, PresentRequestError } from "./http";
import { DraftSync, LOAD_RETRY_MS, READ_ONLY_MAX_RETRIES, READ_ONLY_RETRY_MS, claimServiceDraft, currentWriter, loadServiceDraft, probeServiceDraft, releaseServiceDraft, type DraftSaveState, type StoredDraft } from "./draft-store";
import {
  annotatableAncestor,
  annotatableElements,
  captureDocument,
  captureElement,
  captureRegion,
  captureResolution,
  captureSelection,
  enclosingTarget,
  isTextualTarget,
  resolveElement,
  resolveEntity,
  resolveRegion,
  resolveTextRanges,
  resolveTarget,
  STROKE_PADDING_PX,
} from "./selection";
import type { CapturedTarget, Point } from "./selection";
import { fitCrops, withoutPicture } from "./budget";
import { captureRectJpeg, entityCropPadding, paddedRect, userSpaceBox } from "./excerpt";
import {
  applyAppearance,
  initialAppearance,
  persistAppearance,
  watchSystemMode,
} from "./theme";

interface ChromeProps {
  readonly config: ChromeConfig;
  readonly documentRoot: HTMLElement;
  /** The draft the service keeps for this session; null when it did not answer. */
  readonly stored?: StoredDraft<Draft> | null;
  /** The first load of the draft failed; the page loads it again (R2). */
  readonly loadFailed?: boolean;
}

interface Section {
  readonly id: string;
  readonly label: string;
  readonly level: 2 | 3;
}

type CaptureMode = "element" | "region" | null;
type HintMode = "text" | "element" | "region";
type TargetKind = "text" | "element" | "region" | "document";
interface RegionDraft {
  readonly start: Point;
  readonly current: Point;
}
interface PendingPin {
  readonly captured: CapturedTarget;
  readonly clientX: number;
  readonly clientY: number;
  readonly targetRect?: DOMRect;
  /** The element an element pin resolved to, for "select enclosing". */
  readonly element?: Element | undefined;
  /** The top of the selected line, where a text note's marker points. */
  readonly lineTop?: number;
}
type Focusable = HTMLElement | SVGElement;
interface PinOptions {
  readonly targetRect?: DOMRect;
  readonly openComposer?: boolean;
  readonly element?: Element;
  readonly lineTop?: number;
}
interface DragGesture {
  x0: number;
  y0: number;
  moved: boolean;
  region: boolean;
  forceRegion: boolean;
  proseOnly: boolean;
  // The press landed on the highlight of the text pin it discarded.
  releasedText: boolean;
}

function targetKindOf(target: Pick<PendingFeedback, "selector" | "element_selector" | "region_selector">): TargetKind {
  if (target.selector) return "text";
  if (target.region_selector?.scope === "document" && target.region_selector.width_ppm === 1_000_000 && target.region_selector.height_ppm === 1_000_000) return "document";
  if (target.region_selector) return "region";
  return "element";
}

// One word per kind everywhere the reviewer reads it: float, composer, rail,
// marker and status (the summaries in selection.ts start with the same word).
const kindLabels: Readonly<Record<TargetKind, string>> = { text: "Text", element: "Element", region: "Area", document: "Whole document" };
/** Outside the review text, a press on one of these acts on the chrome; its release never pins a selection. */
const PRESS_OWNERS = "button, a, input, textarea, select, summary, label, [role=button], .cf-capture-tools, .cf-float, [data-testid=composer]";

// The one instruction the hint, the empty rail and the status line share.
const COMMENT_INSTRUCTION = "Select words, click any part, or drag a box; hold Shift to start a box on words.";
const BUBBLE_PATH = "M21 12a8 8 0 0 1-8 8H7l-4 3V12a8 8 0 1 1 18 0Z";
const TOUCH_INSTRUCTION = "Select words, tap a part, or use Select area to drag a box.";
/** The instruction for this screen: a phone or touch screen has no Shift key. */
function commentInstruction(): string {
  return window.matchMedia(runtime.compactQuery).matches || navigator.maxTouchPoints > 0 ? TOUCH_INSTRUCTION : COMMENT_INSTRUCTION;
}


/** Short float/composer quote: the summary minus its "Text:/Element:/Area:" prefix. */
function captureQuote(captured: CapturedTarget): string {
  const quote = captured.summary.replace(/^(Text|Element|Area):\s*/, "");
  return quote.length > 48 ? `${quote.slice(0, 48)}…` : quote;
}

const skinPills: readonly UtilityTheme[] = ["graphite", "slate", "sage"];
const themeLabels: Readonly<Record<UtilityTheme, string>> = {
  graphite: "Graphite",
  slate: "Slate",
  sage: "Sage",
};
const typefacePills: readonly Typeface[] = ["archivo", "inter", "plex"];
const typefaceLabels: Readonly<Record<Typeface, string>> = {
  archivo: "Archivo",
  inter: "Inter",
  plex: "Plex Sans",
};
const scalePills: readonly TypeScale[] = ["compact", "default", "large"];
const scaleLabels: Readonly<Record<TypeScale, string>> = {
  compact: "Compact",
  default: "Default",
  large: "Large",
};
const modeLabels: Readonly<Record<AppearanceMode, string>> = {
  light: "Light",
  dark: "Dark",
  system: "System",
};

/** How long End review waits for a form answer's receipt before naming it (R6). */
const FORM_SEND_WAIT_MS = 10_000;

/** What End review says when the block of unsaved words could not be saved (F1). */
const END_BLOCKED_TEXT = "The review was not ended, because this text could not be saved.";

/** What a window says when it shows an old copy of a draft the service moved on from (F2). */
const STALE_COPY_TEXT = "This copy is older than the saved draft. Another window changed it or sent it. Choose Edit here to go on with the saved draft; these words stay to copy.";

/** What a window says once another window writes the review. */
const OTHER_WINDOW_TEXT = "This review is open in another window. You can go on here with Edit here.";

const SPEECH_PATH =
  "M4 3.5A3.5 3.5 0 0 1 7.5 0h9A3.5 3.5 0 0 1 20 3.5v8A3.5 3.5 0 0 1 16.5 15H11l-4.2 3.4c-.7.55-1.8.05-1.8-.85V15H7.5A3.5 3.5 0 0 1 4 11.5v-8Z";

export function Chrome({ config, documentRoot, stored = null, loadFailed = false }: ChromeProps) {
  const [appearance, setAppearance] = useState(initialAppearance);
  // An unsent review (its notes with their pictures, verdict, summary and
  // open editor) is kept by the service with the session (A1), so it
  // survives a reload, a closed window, `present close`, the end of the
  // owning process and a computer that slept, until it is sent or the
  // reviewer discards it. This tab's session storage holds a copy without
  // pictures for when the service cannot be reached.
  const [chosen] = useState(() => chooseDraft(stored, readDraft(config.session_id)));
  const draft = chosen.draft;
  const [saveState, setSaveState] = useState<DraftSaveState>("saved");
  // One window writes. A window opened while another writes only looks; a
  // window whose writing another took turns read-only at its next save or
  // when it gets the focus. Its words stay on screen to read and copy, and
  // nothing of it is saved or sent until the reviewer chooses Edit here.
  const startsReadOnly = chosen.readOnly || (stored !== null && stored.writer === null);
  // This window shows an old copy of a draft the service moved on from:
  // another window changed or sent it (F2).
  const [staleCopy, setStaleCopy] = useState(chosen.staleCopy);
  const [readOnly, setReadOnly] = useState(startsReadOnly);
  // What this window showed and had not saved when Edit here loaded the
  // saved draft (2): kept with the draft until the reviewer closes it.
  const [notSaved, setNotSaved] = useState(draft?.notSaved ?? "");
  const [notSavedForms, setNotSavedForms] = useState(draft?.notSavedForms ?? "");
  const notSavedBlock = joined([notSaved, notSavedForms]);
  // End review stopped because the block could not be saved (F1).
  const [endBlocked, setEndBlocked] = useState(false);
  // Whether the service has given this page its draft, so the page saves to
  // it. After a failed first load it turns on once a later load works (R2).
  const serviceRef = useRef(Boolean(stored));
  const [serviceReady, setServiceReady] = useState(Boolean(stored));
  // The draft as the page shows it, for a draft loaded late.
  const shownDraftRef = useRef<Draft | null>(null);
  const syncRef = useRef<DraftSync<Draft> | null>(null);
  // The first write is what was just restored or loaded: it is no change to
  // save. Words restored from the tab's copy are not in the service yet, so
  // they are saved at once.
  const skipSaveRef = useRef(!draft || draft === stored?.draft);
  // Whether this window holds changes made here that have not been confirmed
  // saved to the service; separate from what was only displayed from disk.
  const localDirtyRef = useRef(Boolean(draft && draft !== stored?.draft));
  if (!syncRef.current) {
    syncRef.current = new DraftSync<Draft>(
      stored,
      // A save names the review it is about to send (4), while its words are
      // still exactly that review's: the service then drops the whole draft
      // once the review is stored, so a draft that also holds other words
      // (an open editor, form answers, the block of unsaved words) names none.
      (saved) => saved?.attempt && saved.verdict && !saved.editor && !Object.keys(saved.forms ?? {}).length && !saved.notSaved && !saved.notSavedForms
        && saved.attempt.fingerprint === reviewFingerprint(config.revision, saved.verdict, saved.instruction, saved.notes)
        ? saved.attempt.eventId : null,
      (state) => {
        setSaveState(state);
        // The service has every word: the tab's copy is no longer newer, and
        // goes when the session closed while this save was on its way (B6).
        if (state === "saved") {
          localDirtyRef.current = false;
          (closedRef.current ? clearDraft : markTabSaved)(config.session_id);
        }
        if (state === "failed") announceNotice("Your draft is not saved. Keep this window open; it tries again with your next change.");
        else if (state === "too_large") announceNotice("Your draft is too large to save. Send the review, or remove a picture.");
      },
      () => {
        setReadOnly(true);
        announceNotice(OTHER_WINDOW_TEXT);
      },
      (sent) => {
        // The service had stored this review already and kept none of it.
        dropSent(sent);
        announceNotice("This review was already received. Its notes are cleared here.");
      },
      startsReadOnly,
    );
  }
  const closedRef = useRef(false);
  const [sessionClosed, setSessionClosed] = useState(false);
  // Closure is latched once any route reports it: the poll, a refused review
  // or a refused answer. The draft goes, and every form learns of it once.
  const closeSession = (announce: boolean): void => {
    if (closedRef.current) return;
    closedRef.current = true;
    setSessionClosed(true);
    // The draft stays with the session (A1): the same review shows it again
    // when it is opened. Only sending it or discarding it removes it. The
    // tab's copy goes once the service holds every word (B6).
    if (!serviceRef.current || !syncRef.current?.unsaved) clearDraft(config.session_id);
    documentRoot.dispatchEvent(new CustomEvent<SessionEventDetail>(SESSION_EVENT, { detail: "session_closed" }));
    if (announce) announceNotice("This review session is closed.");
  };
  const closeSessionRef = useRef(closeSession);
  closeSessionRef.current = closeSession;
  const [notes, setNotes] = useState<readonly PendingFeedback[]>(draft?.notes ?? []);
  // Notes whose picture is still being made: stored with the draft, not yet in the list.
  const [saving, setSaving] = useState<readonly { readonly pin: PendingPin; readonly note: PendingFeedback }[]>([]);
  // The number of a review the service has not confirmed, for a second try.
  const [attempt, setAttempt] = useState(draft?.attempt ?? null);
  // A verdict belongs to the revision it was chosen on: after a newer one,
  // or from a draft that names none, it is chosen again.
  const [verdict, setVerdict] = useState<ReviewVerdict | "">((draft?.revision === config.revision && draft.verdict) || "");
  // A verdict cleared that way is named until another one is chosen.
  // The mark is stored with the draft, so later reloads still name it.
  const [verdictCleared, setVerdictCleared] = useState(Boolean(draft?.verdictCleared) || (Boolean(draft?.verdict) && draft?.revision !== config.revision));
  // Its notice shows at once, also with the notes closed, until a verdict is
  // chosen or the reviewer dismisses it; the question before the end stays.
  const [verdictNotice, setVerdictNotice] = useState(() => verdictCleared);
  // Once a verdict is chosen, no text still asks for it: the restore notice
  // and the status line lose the sentence about the cleared one.
  const dropAgain = (): void => {
    setRestoreNotice((notice) => (notice && withoutAgain(notice)) || null);
    setStatus((current) => withoutAgain(current) || "Ready for review.");
  };
  const [instruction, setInstruction] = useState(draft?.instruction ?? "");
  // Form answers entered and not sent, kept with the review draft (A3).
  const [forms, setForms] = useState<Readonly<Record<string, FormDraft>>>(draft?.forms ?? {});
  const [status, setStatus] = useState(() => draftNotice(draft, config.revision) ?? "Ready for review.");
  const [busy, setBusy] = useState(false);
  // Nothing that changes the review works while busy or in a read-only window.
  const locked = busy || readOnly;
  const [activeSection, setActiveSection] = useState<string | null>(null);
  const [eventMessage, setEventMessage] = useState<string | null>(null);
  const [commentMode, setCommentMode] = useState(false);
  const [panelOpen, setPanelOpen] = useState(false);
  const [sheetExpanded, setSheetExpanded] = useState(false);
  const [captureMode, setCaptureMode] = useState<CaptureMode>(null);
  const [regionDraft, setRegionDraft] = useState<RegionDraft | null>(null);
  const [markerEpoch, setMarkerEpoch] = useState(0);
  const [hintMode, setHintMode] = useState<HintMode>("element");
  const [pendingPin, setPendingPin] = useState<PendingPin | null>(draft?.editor?.pin ?? null);
  const [composerOpen, setComposerOpen] = useState(Boolean(draft?.editor));
  const [composerBody, setComposerBody] = useState(draft?.editor?.body ?? "");
  const [editingId, setEditingId] = useState<string | null>(draft?.editor?.editingId ?? null);
  const [discardPrompt, setDiscardPrompt] = useState<string | null>(null);
  // Every draft note removed since the last review was sent, newest last (A8).
  const [removed, setRemoved] = useState<readonly RemovedNote[]>(draft?.removed ?? []);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [sentCount, setSentCount] = useState(0);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const [markerLayer, setMarkerLayer] = useState<HTMLElement | null>(null);
  // Toast: confirmations and session notices must stay visible when the rail
  // (and its status line) is closed — pass10 grammar. Sticky for session-level
  // notices; timed for confirmations.
  const [sentReview, setSentReview] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimerRef = useRef(0);
  const toastStickyRef = useRef(false);
  const showToast = (message: string, opts?: { sticky?: boolean }): void => {
    clearTimeout(toastTimerRef.current);
    setToast(message);
    toastStickyRef.current = Boolean(opts?.sticky);
    if (!opts?.sticky) toastTimerRef.current = setTimeout(() => setToast(null), 3400);
  };
  const announceNotice = (notice: string): void => {
    setStatus(notice);
    showToast(notice, { sticky: true });
  };

  const dockRef = useRef<HTMLElement>(null);
  const hintRef = useRef<HTMLDivElement>(null);
  const floatRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [restoreNotice, setRestoreNotice] = useState<string | null>(null);
  const [verdictError, setVerdictError] = useState<string | null>(null);
  const [instructionError, setInstructionError] = useState<string | null>(null);
  const [moreBelow, setMoreBelow] = useState(false);
  const composerTextRef = useRef<HTMLTextAreaElement>(null);
  const regionDraftRef = useRef<RegionDraft | null>(null);
  // Held from the first step of a submit to its end (C071-1): crop fitting
  // awaits, and nothing that goes into the review may change meanwhile. A
  // withdrawal and the end of the session hold it too, so only one of the
  // three is under way. Taking it returns false while another has it.
  const submittingRef = useRef(false);
  const hold = (on: boolean): boolean => {
    if (on && submittingRef.current) return false;
    submittingRef.current = on;
    setBusy(on);
    return true;
  };
  // The notes being saved, by the pin each was written on. A note joins the
  // list only once its picture is made, so a review waits for these first.
  const savesRef = useRef(new Map<PendingPin, Promise<void>>());
  const notesRef = useRef<readonly PendingFeedback[]>(notes);
  const commentModeRef = useRef(false);
  const captureModeRef = useRef<CaptureMode>(null);
  const notesCountRef = useRef(0);
  const dragGestureRef = useRef<DragGesture | null>(null);
  // Only the toolbar uses this stash: focusing its button can collapse the
  // native selection. Debounced gestures always recapture the live range.
  const toolbarSelectionRef = useRef<CapturedTarget | null>(null);
  const lastPinnedSelectionRef = useRef<string>("");
  // The debounced selection pin (TSK-159). A ref, so an explicit capture can
  // cancel it: the effect that owns it is only torn down after the next paint.
  const selectionPinTimerRef = useRef(0);
  // The primary button is down anywhere in the window, and where it went
  // down. While it is held no selection pin is armed or fires (TSK-160).
  const pointerHeldRef = useRef(false);
  const pressTargetRef = useRef<Element | null>(null);
  const composerOpenRef = useRef(false);
  const pendingPinRef = useRef<PendingPin | null>(null);
  // The keyboard handler outlives the render it was made in, so it reads this.
  const editingIdRef = useRef<string | null>(null);
  const pinCaptureRef = useRef<(c: CapturedTarget, x: number, y: number, o?: PinOptions) => void>(() => undefined);
  const saveComposerRef = useRef<() => void>(() => undefined);
  const settingsOpenRef = useRef(false);
  const shiftRef = useRef(false);
  const hotRef = useRef<Element | null>(null);
  const hotSelRef = useRef<Element | null>(null);
  // Client-side marker placement hints (never sent to the server): for a text
  // note, the vertical fraction of the selection's first line in its block.
  const markerMetaRef = useRef(new Map<string, { ay: number }>());
  // Where an edit was initiated (marker or note row) — positions the composer.
  const editAtRef = useRef<{ x: number; y: number } | null>(null);

  const sections = useMemo(() => readSections(documentRoot), [documentRoot, config.revision]);
  commentModeRef.current = commentMode;
  captureModeRef.current = captureMode;
  notesCountRef.current = notes.length;
  notesRef.current = notes;
  composerOpenRef.current = composerOpen;
  pendingPinRef.current = pendingPin;
  editingIdRef.current = editingId;
  settingsOpenRef.current = settingsOpen;
  const railVisible = commentMode && panelOpen;
  // The float is placed near the pointer, then clamped inside the viewport and
  // left of an open desktop notes rail (re-checked when the panel opens or
  // the window resizes), so ESC and the action row are never cut off (QA defect 7).
  // In read-only compact layout the composer also clamps above the bottom sheet
  // (upper edge winning on short viewports) so Edit here remains clickable.
  useLayoutEffect(() => {
    const place = (): void => {
      const float = composerOpen ? composerRef.current : floatRef.current;
      if (!float) return;
      // Beside a desktop notes rail the editor and chip stay left of it, so
      // they never cover the notes or the verdict.
      const dock = dockRef.current;
      const dockOpen = Boolean(dock && dock.dataset.open === "true");
      const compact = sheetLayout();
      const right = dockOpen && !compact ? dock!.getBoundingClientRect().left : window.innerWidth;
      const width = float.offsetWidth;
      const height = float.offsetHeight;
      const pad = runtime.lengths.px8;
      const clampLeft = (left: number) => Math.min(Math.max(pad, left), Math.max(pad, right - width - pad));
      const clampTop = (top: number) => Math.min(Math.max(pad, top), Math.max(pad, window.innerHeight - height - pad));
      const target = pendingPin?.targetRect ?? (editAtRef.current ? new DOMRect(editAtRef.current.x, editAtRef.current.y, 0, 0) : null);
      if (target) {
        let left = clampLeft(target.left);
        let top = target.bottom + runtime.lengths.px12;
        if (top + height > window.innerHeight - runtime.lengths.px64) top = target.top - height - runtime.lengths.px12;
        if (top < pad && target.right + width + pad <= right - pad) {
          left = target.right + pad;
          top = clampTop(target.top);
        } else if (top < pad && target.left - width - pad >= pad) {
          left = target.left - width - pad;
          top = clampTop(target.top);
        } else if (top < pad) {
          top = clampTop(target.bottom + pad);
        }
        float.style.left = `${left}px`;
        float.style.top = `${top}px`;
      }
      const rect = float.getBoundingClientRect();
      const dockTop = composerOpen && readOnly && compact && dockOpen ? dock!.getBoundingClientRect().top : null;
      const maxTop = dockTop !== null
        ? Math.min(window.innerHeight - height - pad, dockTop - height - pad)
        : window.innerHeight - height - pad;
      const finalLeft = clampLeft(rect.left);
      const finalTop = Math.max(pad, Math.min(rect.top, maxTop));
      float.style.left = `${finalLeft}px`;
      float.style.top = `${finalTop}px`;
      float.style.zIndex = dockTop !== null && finalTop + height > dockTop ? "50" : "";
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [pendingPin, composerOpen, discardPrompt, railVisible, sheetExpanded, readOnly]);
  // The restore notice is read in the panel: it clears itself a few seconds
  // after the panel first shows it.
  useEffect(() => {
    if (!restoreNotice || !railVisible) return undefined;
    const timer = setTimeout(() => setRestoreNotice(null), 8000);
    return () => clearTimeout(timer);
  }, [restoreNotice, railVisible]);
  // The notes list says when more notes sit below its fold, and stops saying
  // it once the reviewer has scrolled to the last one.
  useLayoutEffect(() => {
    const list = bodyRef.current;
    if (!list) return undefined;
    const measure = (): void => setMoreBelow(list.scrollTop + list.clientHeight < list.scrollHeight - 2);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(list);
    // Earlier feedback loads and opens on its own, so content changes count too.
    const content = new MutationObserver(measure);
    content.observe(list, { childList: true, subtree: true, attributes: true, characterData: true });
    list.addEventListener("scroll", measure, { passive: true });
    return () => { observer.disconnect(); content.disconnect(); list.removeEventListener("scroll", measure); };
  }, [notes, railVisible, sheetExpanded, historyOpen, removed, sentReview]);
  // A timed hint about the sheet ("the Comment button opens your notes") is
  // stale once the sheet is open; a sticky notice stays.
  useEffect(() => {
    if (!railVisible || !sheetLayout() || toastStickyRef.current) return;
    clearTimeout(toastTimerRef.current);
    setToast(null);
  }, [railVisible]);
  // In compact layout a read-only window keeps Edit here inside the notes
  // sheet, so expand it when the sheet opens or turns read-only.
  useEffect(() => {
    if (readOnly && railVisible) setSheetExpanded(true);
  }, [readOnly, railVisible]);

  // The instruction can wrap at phone widths or with a larger display scale.
  // Keep the queue header below it, so its count and actions stay visible.
  useLayoutEffect(() => {
    const hint = hintRef.current;
    const update = (): void => document.documentElement.style.setProperty("--cf-review-hint-height", `${hint?.getBoundingClientRect().height ?? 0}px`);
    update();
    const observer = hint ? new ResizeObserver(update) : null;
    if (hint) observer?.observe(hint);
    return () => { observer?.disconnect(); document.documentElement.style.removeProperty("--cf-review-hint-height"); };
  }, [commentMode]);

  const clearHot = (): void => {
    hotRef.current?.classList.remove("cf-hot");
    hotRef.current = null;
    hotSelRef.current?.classList.remove("cf-hot-sel");
    hotSelRef.current = null;
  };
  // Discarding a text capture also releases its native highlight. A press on a
  // live highlight (even at its edge) starts a native text drag instead of a
  // new selection, at once on Linux and Windows, so no new capture follows.
  const releaseCapturedSelection = (pin: PendingPin | null): void => {
    if (!pin?.captured.selector) return;
    const selection = window.getSelection();
    if (selection?.rangeCount && documentRoot.contains(selection.getRangeAt(0).commonAncestorContainer)) {
      selection.removeAllRanges();
    }
  };
  // Whether a text pin's live highlight covers a viewport point.
  const capturedSelectionCovers = (pin: PendingPin | null, x: number, y: number): boolean => {
    if (!pin?.captured.selector) return false;
    const selection = window.getSelection();
    if (!selection?.rangeCount) return false;
    const range = selection.getRangeAt(0);
    if (!documentRoot.contains(range.commonAncestorContainer)) return false;
    return Array.from(range.getClientRects()).some(
      (rect) => x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom,
    );
  };
  const setHot = (element: Element | null): void => {
    if (hotRef.current === element) return;
    hotRef.current?.classList.remove("cf-hot");
    hotRef.current = element;
    element?.classList.add("cf-hot");
  };
  const setHotSel = (element: Element | null): void => {
    hotSelRef.current?.classList.remove("cf-hot-sel");
    hotSelRef.current = element;
    element?.classList.add("cf-hot-sel");
  };

  const armComment = (on: boolean): void => {
    if (!on && heldByEditor()) return;
    setCommentMode(on);
    commentModeRef.current = on;
    if (!on) {
      closeComposer();
      toolbarSelectionRef.current = null;
      setPanelOpen(false);
      setCaptureMode(null);
      captureModeRef.current = null;
      dragGestureRef.current = null;
      window.getSelection()?.removeAllRanges();
      setStatus(notesCountRef.current ? `${notesCountRef.current} note${notesCountRef.current === 1 ? "" : "s"} saved as drafts · Comment off` : "Ready for review.");
    } else {
      setPanelOpen(true);
      setSheetExpanded(!sheetLayout() || notesCountRef.current > 0 || composerOpenRef.current || Boolean(syncRef.current?.readOnly));
      setHintMode("element");
      setStatus(commentInstruction());
    }
  };

  useEffect(() => {
    applyAppearance(appearance);
    persistAppearance(appearance);
    if (appearance.mode !== "system") return undefined;
    return watchSystemMode(() => applyAppearance(appearance));
  }, [appearance]);

  // Each palette pill shows the canvas and accent of the skin it selects,
  // read from the live custom properties rather than from a second hard coded
  // copy of the token table: the root attribute is moved, the computed value
  // is read, and the attribute is put back within the same task, so no
  // intermediate state is ever painted.
  useEffect(() => {
    if (!settingsOpen) return;
    const element = document.documentElement;
    const computed = getComputedStyle(element);
    const current = element.dataset.cfTheme;
    for (const pill of document.querySelectorAll<HTMLButtonElement>("[data-testid=\"skin-pills\"] button[data-skin]")) {
      element.dataset.cfTheme = pill.dataset.skin!;
      pill.style.setProperty("--pill-canvas", computed.getPropertyValue("--cf-canvas").trim());
      pill.style.setProperty("--pill-accent", computed.getPropertyValue("--cf-accent").trim());
    }
    if (current === undefined) delete element.dataset.cfTheme;
    else element.dataset.cfTheme = current;
    return undefined;
  }, [appearance, settingsOpen]);

  // A layout effect: the stored draft changes in the same step as the notes
  // on the page, so a reload never brings back a note that was just sent.
  useLayoutEffect(() => {
    if (closedRef.current) return;
    // A pin is stored with its target and place, without its live element.
    const pin = pendingPin && { ...pendingPin, element: undefined };
    // The editor of a note being saved is stored as an edit of that note.
    const kept = [...notes, ...saving.map(({ note }) => note)];
    const edited = editingId ?? saving.find((save) => save.pin === pendingPin)?.note.client_id ?? null;
    const editor = composerOpen && isUnsaved(composerBody, edited, kept) ? { body: composerBody, editingId: edited, pin } : null;
    const next: Draft = { revision: config.revision, notes: kept, verdict, instruction, editor, attempt, forms, removed, notSaved, notSavedForms, ...(verdictCleared ? { verdictCleared } : {}) };
    const sync = syncRef.current!;
    shownDraftRef.current = next;
    writeDraft(config.session_id, sync.unsaved || !skipSaveRef.current ? { ...next, unsavedSince: sync.version } : next);
    // A page whose service has not given it the draft yet keeps the tab's
    // copy only, until a later load works (R2). A read-only window saves
    // nothing: DraftSync keeps its words as unsaved.
    if (!skipSaveRef.current) {
      localDirtyRef.current = true;
      if (serviceRef.current) sync.schedule(hasDraft(next) ? next : null);
    }
    skipSaveRef.current = false;
  }, [notes, saving, verdict, instruction, composerOpen, composerBody, editingId, pendingPin, attempt, forms, removed, notSaved, notSavedForms, verdictCleared]);
  // A failed first load is tried again until the service answers (R2).
  // Nothing is merged: when only one side holds words, those are the draft;
  // when both do, this window shows its own words read-only, and Edit here
  // loads the saved draft.
  useEffect(() => {
    if (!loadFailed) return undefined;
    let stopped = false;
    let timer = 0;
    const attemptLoad = async (): Promise<void> => {
      const load = await loadServiceDraft<Draft>();
      if (stopped || closedRef.current) return;
      if (load.state !== "loaded") {
        if (load.state === "failed") timer = window.setTimeout(() => { void attemptLoad(); }, LOAD_RETRY_MS);
        return;
      }
      const sync = syncRef.current!;
      const shown = shownDraftRef.current;
      const saved = usableDraft(load.stored.draft);
      const dirty = localDirtyRef.current;
      sync.claim(load.stored);
      serviceRef.current = true;
      setServiceReady(true);
      // Another window writes: this one only looks (1).
      if (load.stored.writer === null) {
        setReadOnly(true);
        announceNotice(OTHER_WINDOW_TEXT);
        if (saved && !dirty) applyDraft(saved);
        return;
      }
      if (saved && dirty && !draftsMatch(shown, saved)) {
        void releaseServiceDraft(load.stored.writer);
        sync.standAside();
        return;
      }
      if (saved) {
        localDirtyRef.current = false;
        applyDraft(saved);
      } else if (dirty && shown && hasDraft(shown)) {
        localDirtyRef.current = true;
        sync.schedule(shown);
      }
    };
    timer = window.setTimeout(() => { void attemptLoad(); }, LOAD_RETRY_MS);
    return () => { stopped = true; window.clearTimeout(timer); };
  }, []);
  // A form's entries are read when they change, and when an answer is stored.
  useEffect(() => {
    // An answer to a question no form on this page asks any more stays.
    const onFormDraft = (): void => setForms((current) => ({
      ...Object.fromEntries(Object.entries(current).filter(([key]) => !hasForm(key))),
      ...formDrafts(),
    }));
    documentRoot.addEventListener(FORM_DRAFT_EVENT, onFormDraft);
    return () => documentRoot.removeEventListener(FORM_DRAFT_EVENT, onFormDraft);
  }, [documentRoot]);
  // Takes what still equals the stored review `sent` out of the page and its
  // draft. What was written since stays, and is saved in its place.
  function dropSent(sent: Draft): void {
    const left = withoutSent(shownDraftRef.current!, sent);
    skipSaveRef.current = true;
    // A note whose picture is still being made is in the draft only.
    notesRef.current = notesRef.current.filter((note) => left.notes.includes(note));
    setNotes(notesRef.current);
    setInstruction(left.instruction);
    setVerdict(left.verdict);
    setAttempt(left.attempt!);
    setRemoved(left.removed!);
    // An editor open on a sent note holds nothing new and has no note to save to.
    if (editingIdRef.current && !left.editor) closeComposer();
    if (serviceRef.current) syncRef.current!.schedule(hasDraft(left) ? left : null);
  }
  // A restored editor opens Comment mode (expanded in compact layout), on both
  // first load and a later retry that applies the saved draft.
  function openForEditor(saved: Draft | null): void {
    if (saved?.editor) armComment(true);
  }
  // The whole saved draft goes into the page, in place of what it shows:
  // after Edit here, or a late load while the page held nothing.
  function applyDraft(saved: Draft | null): void {
    if (closedRef.current) return;
    skipSaveRef.current = true;
    notesRef.current = saved?.notes ?? [];
    notesCountRef.current = notesRef.current.length;
    setNotes(saved?.notes ?? []);
    setNotSaved(saved?.notSaved ?? "");
    setNotSavedForms(saved?.notSavedForms ?? "");
    const nextVerdict = (saved?.revision === config.revision && saved.verdict) || "";
    const nextCleared = Boolean(saved?.verdictCleared) || (Boolean(saved?.verdict) && saved?.revision !== config.revision);
    setVerdict(nextVerdict);
    setVerdictCleared(nextCleared);
    setVerdictNotice(nextCleared);
    setInstruction(saved?.instruction ?? "");
    setRemoved(saved?.removed ?? []);
    setAttempt(saved?.attempt ?? null);
    const hasEditor = Boolean(saved?.editor);
    composerOpenRef.current = hasEditor;
    setComposerOpen(hasEditor);
    setComposerBody(saved?.editor?.body ?? "");
    setEditingId(saved?.editor?.editingId ?? null);
    setPendingPin(saved?.editor?.pin ?? null);
    const savedForms = saved?.forms ?? {};
    restoreFormDrafts(savedForms);
    setForms(savedForms);
    openForEditor(saved);
  }
  // Edit here: this window takes the writing and loads the saved draft.
  // What it showed and had not saved goes into the block "Not saved from
  // this window" first, so no word is dropped (2).
  const editHere = async (): Promise<void> => {
    const load = await claimServiceDraft<Draft>(true);
    if (load.state !== "loaded") {
      announceNotice("The saved draft could not be loaded. Try Edit here again.");
      return;
    }
    const saved = usableDraft(load.stored.draft);
    const { words, answers, notes: whole } = notInSaved(shownDraftRef.current!, saved);
    syncRef.current!.claim(load.stored);
    serviceRef.current = true;
    setServiceReady(true);
    applyDraft(saved);
    // A note comes back whole, with its place and picture, through Undo.
    setRemoved([...(saved?.removed ?? []), ...whole]);
    setNotSaved(words);
    setNotSavedForms(answers);
    // The block is saved with the draft at once, so a reload keeps it.
    localDirtyRef.current = whole.length > 0 || words !== (saved?.notSaved ?? "") || answers !== (saved?.notSavedForms ?? "");
    skipSaveRef.current = !localDirtyRef.current;
    setReadOnly(false);
    setStaleCopy(false);
    setToast(null);
    setStatus("This window shows the saved draft. You can go on here.");
  };
  // A window that gets the focus asks whether it still writes.
  useEffect(() => {
    const onFocus = (): void => { void syncRef.current?.checkWriter(); };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, []);
  // A window that is read-only because of another writer asks calmly until the
  // 90-second lease would have ended, and becomes editable when the claim
  // succeeds without overwriting anything changed here. A provisional stale
  // copy (for example a reload whose own goodbye was still in flight) also
  // asks, and recovers automatically only when the service now holds the exact
  // same draft content; any differing or missing draft stays read-only until
  // Edit here. Two live windows stay as they are.
  useEffect(() => {
    if (!readOnly || !serviceReady || closedRef.current) return undefined;
    let stopped = false;
    let timer = 0;
    let attempts = 0;
    const retry = async (): Promise<void> => {
      if (stopped || closedRef.current) return;
      const probed = await probeServiceDraft<Draft>();
      if (stopped || closedRef.current) return;
      if (probed.state === "ok" && probed.free) {
        const saved = usableDraft(probed.draft);
        const shown = usableDraft(shownDraftRef.current);
        if (staleCopy) {
          // Automatic recovery from a stale copy is allowed only when the
          // service now holds the exact same draft (e.g. a delayed goodbye
          // landed and released the lease). Never auto-claim when the draft
          // is gone or differs.
          if (saved === null || shown === null || !sameDraftContent(shown, saved)) return;
          const claimed = await claimServiceDraft<Draft>(false);
          if (stopped || closedRef.current) return;
          if (claimed.state === "loaded" && claimed.stored.writer !== null) {
            const claimedSaved = usableDraft(claimed.stored.draft);
            const currentShown = usableDraft(shownDraftRef.current);
            if (claimedSaved === null || currentShown === null || !sameDraftContent(currentShown, claimedSaved)) {
              void releaseServiceDraft(claimed.stored.writer);
              return;
            }
            syncRef.current!.claim(claimed.stored);
            localDirtyRef.current = false;
            applyDraft(claimedSaved);
            setStaleCopy(false);
            setReadOnly(false);
            setToast((current) => (current === OTHER_WINDOW_TEXT || current === STALE_COPY_TEXT ? null : current));
            setStatus("This window can edit the draft now.");
            return;
          }
        } else {
          const editedHere = localDirtyRef.current && !draftsMatch(shownDraftRef.current, saved);
          // Never overwrite edits made in this window or merge diverging drafts.
          if (editedHere && saved !== null) return;
          const claimed = await claimServiceDraft<Draft>(false);
          if (stopped || closedRef.current) return;
          if (claimed.state === "loaded" && claimed.stored.writer !== null) {
            const claimedSaved = usableDraft(claimed.stored.draft);
            const claimedEditedHere = localDirtyRef.current && !draftsMatch(shownDraftRef.current, claimedSaved);
            if (claimedEditedHere && claimedSaved !== null) {
              void releaseServiceDraft(claimed.stored.writer);
              return;
            }
            syncRef.current!.claim(claimed.stored);
            if (claimedEditedHere) {
              if (shownDraftRef.current && hasDraft(shownDraftRef.current)) {
                localDirtyRef.current = true;
                syncRef.current!.schedule(shownDraftRef.current);
              }
            } else {
              // Nothing diverges in this window: adopt the service state as is
              // (including an empty draft after another window submitted) and save nothing.
              localDirtyRef.current = false;
              applyDraft(claimedSaved);
            }
            setReadOnly(false);
            setToast((current) => (current === OTHER_WINDOW_TEXT ? null : current));
            setStatus("This window can edit the draft now.");
            return;
          }
        }
      }
      attempts += 1;
      if (attempts < READ_ONLY_MAX_RETRIES) {
        timer = window.setTimeout(() => { void retry(); }, READ_ONLY_RETRY_MS);
      }
    };
    timer = window.setTimeout(() => { void retry(); }, READ_ONLY_RETRY_MS);
    return () => { stopped = true; window.clearTimeout(timer); };
  }, [readOnly, staleCopy, serviceReady]);
  // Before the window closes the page asks only while something is not saved.
  useEffect(() => {
    const onBeforeUnload = (event: BeforeUnloadEvent): void => {
      if (closedRef.current) return;
      // Before the service took the draft, only the tab's copy holds it,
      // without pictures and form answers (R2).
      const waiting = loadFailed && !serviceRef.current && shownDraftRef.current !== null && hasDraft(shownDraftRef.current);
      if (!waiting && !syncRef.current?.unsaved) return;
      // Flush normally without releasing the writer so cancelling close keeps
      // writing; pagehide sends the atomic goodbye save + release on unload.
      void syncRef.current?.flush();
      event.preventDefault();
      event.returnValue = "";
    };
    const onPageHide = (): void => syncRef.current?.flushOnHide();
    const onHidden = (): void => { if (document.visibilityState === "hidden") void syncRef.current?.flush(); };
    window.addEventListener("beforeunload", onBeforeUnload);
    window.addEventListener("pagehide", onPageHide);
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      window.removeEventListener("beforeunload", onBeforeUnload);
      window.removeEventListener("pagehide", onPageHide);
      document.removeEventListener("visibilitychange", onHidden);
    };
  }, []);
  useEffect(() => {
    // A restored editor belongs to Comment mode, as it did before the reload.
    openForEditor(draft);
    // A restored draft is named in the notes panel, never over the editor,
    // and the notice clears itself after a few seconds.
    const notice = draftNotice(draft, config.revision);
    // A note whose block this version no longer has keeps its text, and the
    // notice says its place is gone.
    const gone = draft ? draft.notes.filter((note) => !blockExists(documentRoot, note.block_id)).length : 0;
    const placeNotice = gone ? ` The place of ${gone} ${gone === 1 ? "note" : "notes"} is gone in this version; ${gone === 1 ? "its" : "their"} text is kept.` : "";
    // Form answers go back in their forms; an answer whose question changed
    // or is gone is named with its text, and stays in the draft. The forms
    // take entries before the draft is loaded: those stay, and are saved.
    const touched = formsTouched();
    const lost = draft?.forms ? restoreFormDrafts(draft.forms, true) : [];
    if (touched) documentRoot.dispatchEvent(new CustomEvent(FORM_DRAFT_EVENT));
    const formNotice = lost.map((form) => ` Your answer to "${form.label}" belongs to a question that changed: ${form.lines.join("; ")}.`).join("");
    if (notice) setRestoreNotice(`${notice}${placeNotice}${formNotice}`);
  }, []);
  useEffect(() => observeSections(documentRoot, setActiveSection), [documentRoot, config.revision]);
  // A form refused with session_closed reports it on the document root.
  useEffect(() => {
    const onSessionEvent = (event: Event): void => {
      if ((event as CustomEvent<SessionEventDetail>).detail === "session_closed") closeSessionRef.current(true);
    };
    documentRoot.addEventListener(SESSION_EVENT, onSessionEvent);
    return () => documentRoot.removeEventListener(SESSION_EVENT, onSessionEvent);
  }, [documentRoot]);
  useEffect(
    () => followSessionEvents(`${config.revision}:${config.event_sequence}:${config.response_sequence}`, handleEvent, setEventMessage),
    [config.session_id, config.revision, config.event_sequence, config.response_sequence],
  );

  useEffect(() => {
    documentRoot.dataset.cfCommenting = commentMode ? "true" : "false";
    if (!commentMode) {
      delete documentRoot.dataset.cfCaptureMode;
      delete documentRoot.dataset.cfCursor;
    }
    return () => {
      delete documentRoot.dataset.cfCommenting;
      delete documentRoot.dataset.cfCursor;
    };
  }, [commentMode, documentRoot]);

  // In-document marker host: markers live in the document coordinate space so
  // they scroll with what they annotate (pass10 gutter behavior).
  useEffect(() => {
    const layer = document.createElement("div");
    layer.className = "cf-marker-layer";
    layer.setAttribute("aria-hidden", "false");
    documentRoot.append(layer);
    setMarkerLayer(layer);
    return () => {
      layer.remove();
      setMarkerLayer(null);
    };
  }, [documentRoot, config.revision]);

  // While commenting, native hit-testing reaches the containing figure/block
  // instead of the iframe document. No overlay can obscure neighboring prose,
  // and the browser retains clipping, transforms and scroll semantics.
  // Only frames present when mode/revision changes are managed, as before.
  // A layout effect, so the frame leaves hit-testing before the first paint
  // of Comment mode. A press the browser still routes into a frame by an
  // older picture is taken over on the window blur (onPointerCancel); focus
  // leaves a managed frame here, so that press makes a new blur.
  useLayoutEffect(() => {
    if (!commentMode) return undefined;
    const frames = [...documentRoot.querySelectorAll("iframe")].map((frame) => {
      if (frame === document.activeElement) focus();
      const value = frame.style.getPropertyValue("pointer-events");
      const priority = frame.style.getPropertyPriority("pointer-events");
      frame.style.setProperty("pointer-events", "none", "important");
      return { frame, value, priority };
    });
    return () => frames.forEach(({ frame, value, priority }) => {
      if (value) frame.style.setProperty("pointer-events", value, priority);
      else frame.style.removeProperty("pointer-events");
    });
  }, [commentMode, documentRoot, config.revision]);

  /* ─── Explicit capture modes (a11y / advanced tools) ─── */
  useEffect(() => {
    if (captureMode !== "element") return undefined;
    // Keyboard stops (SPC-014 B3): entities and annotatable elements in
    // document order. Arrows move, Enter pins, Shift+Enter climbs to the
    // enclosing entity, then the block. The stops are read again on every
    // move: a code block highlighted or a figure drawn while the mode is on
    // replaces its elements, and the stop that had focus can leave the page.
    const stops = (): Focusable[] => annotatableElements(documentRoot).filter((el): el is Focusable => el instanceof HTMLElement || el instanceof SVGElement);
    const initial = stops();
    const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const touched = new Map<Focusable, string | null>();
    let activeIndex = Math.max(0, initial.findIndex((el) => el.contains(previousFocus)));
    // The stop last moved to, focused or not: one inside a closed disclosure
    // takes no focus, and the next move still goes past it.
    let current: Element | null = null;
    const focusCandidate = (candidates: Focusable[], index: number): void => {
      activeIndex = (index + candidates.length) % candidates.length;
      current = candidates[activeIndex] ?? null;
      candidates.forEach((el, i) => {
        if (!touched.has(el)) touched.set(el, el.getAttribute("tabindex"));
        el.tabIndex = i === activeIndex ? 0 : -1;
      });
      candidates[activeIndex]?.focus();
      setHot(candidates[activeIndex] ?? null);
    };
    const focusEnclosing = (from: Element): void => {
      const outer = enclosingTarget(documentRoot, from)?.element;
      if (!(outer instanceof HTMLElement || outer instanceof SVGElement)) return;
      if (!touched.has(outer)) touched.set(outer, outer.getAttribute("tabindex"));
      outer.tabIndex = -1;
      outer.focus();
      setHot(outer);
      current = outer;
      const index = stops().indexOf(outer);
      if (index >= 0) activeIndex = index;
    };
    // A pick opens the composer, which takes focus; leaving the mode then
    // must not hand focus back to the tool that started it.
    let pinned = false;
    const complete = (target: Element): void => {
      const captured = captureElement(documentRoot, target);
      if (captured) {
        const r = target.getBoundingClientRect();
        pinned = true;
        pinCaptureRef.current(captured, r.left, r.top, { openComposer: true });
      } else setStatus("That element cannot take a note. Choose content inside one review block.");
      setHot(null);
      setCaptureMode(null);
      captureModeRef.current = null;
    };
    const pick = (event: MouseEvent): void => {
      if (!(event.target instanceof Element)) return;
      if (event.target.closest("button[data-anchor-block]")) return;
      event.preventDefault();
      event.stopPropagation();
      complete(event.target);
    };
    const keydown = (event: KeyboardEvent): void => {
      if (event.key === "Escape") return;
      if (event.key === "Enter" && event.shiftKey && document.activeElement instanceof Element && documentRoot.contains(document.activeElement)) {
        event.preventDefault();
        focusEnclosing(document.activeElement);
        return;
      }
      if ((event.key === "Enter" || event.key === " ") && document.activeElement instanceof Element && documentRoot.contains(document.activeElement)) {
        event.preventDefault();
        complete(document.activeElement);
        return;
      }
      const offset =
        event.key === "ArrowDown" || event.key === "ArrowRight" ? 1 : event.key === "ArrowUp" || event.key === "ArrowLeft" ? -1 : 0;
      if (offset === 0) return;
      const active = document.activeElement;
      // Focus on the page itself means the stop that had it was replaced;
      // the move resumes from that stop's place in the order.
      const lost = active === null || active === document.body;
      if (!lost && !(active instanceof Element && documentRoot.contains(active))) return;
      const candidates = stops();
      if (candidates.length === 0) return;
      event.preventDefault();
      const at = current instanceof HTMLElement || current instanceof SVGElement ? candidates.indexOf(current) : -1;
      focusCandidate(candidates, (at >= 0 ? at : activeIndex) + offset);
    };
    documentRoot.dataset.cfCaptureMode = "element";
    documentRoot.addEventListener("click", pick, { capture: true });
    documentRoot.ownerDocument.addEventListener("keydown", keydown, { capture: true });
    if (initial.length > 0) focusCandidate(initial, activeIndex);
    return () => {
      delete documentRoot.dataset.cfCaptureMode;
      documentRoot.removeEventListener("click", pick, { capture: true });
      documentRoot.ownerDocument.removeEventListener("keydown", keydown, { capture: true });
      touched.forEach((prev, el) => {
        if (prev === null) el.removeAttribute("tabindex");
        else el.setAttribute("tabindex", prev);
      });
      setHot(null);
      if (!pinned && previousFocus?.isConnected) previousFocus.focus();
    };
  }, [captureMode, documentRoot, notes.length]);

  useEffect(() => {
    if (captureMode !== "region") return undefined;
    let pointerId: number | null = null;
    let startClient: Point | null = null;
    const docPoint = (event: PointerEvent): Point => {
      const root = documentRoot.getBoundingClientRect();
      return { x: event.clientX - root.left, y: event.clientY - root.top };
    };
    const down = (event: PointerEvent): void => {
      if (event.button !== 0) return;
      pointerId = event.pointerId;
      documentRoot.setPointerCapture(pointerId);
      startClient = { x: event.clientX, y: event.clientY };
      const point = docPoint(event);
      const draft = { start: point, current: point };
      regionDraftRef.current = draft;
      setRegionDraft(draft);
      event.preventDefault();
    };
    const move = (event: PointerEvent): void => {
      if (pointerId !== event.pointerId) return;
      const draft = regionDraftRef.current;
      if (draft) {
        const next = { ...draft, current: docPoint(event) };
        regionDraftRef.current = next;
        setRegionDraft(next);
      }
      event.preventDefault();
    };
    const finish = (event: PointerEvent): void => {
      if (pointerId !== event.pointerId) return;
      const point = { x: event.clientX, y: event.clientY };
      const captured = startClient ? captureRegion(documentRoot, startClient, point) : null;
      startClient = null;
      regionDraftRef.current = null;
      setRegionDraft(null);
      if (captured) pinCaptureRef.current(captured, point.x, point.y, { openComposer: true });
      else setStatus("Drag a visible area at least 4×4 pixels inside the document.");
      if (documentRoot.hasPointerCapture(pointerId)) documentRoot.releasePointerCapture(pointerId);
      pointerId = null;
      setCaptureMode(null);
      captureModeRef.current = null;
      event.preventDefault();
    };
    documentRoot.dataset.cfCaptureMode = "region";
    documentRoot.addEventListener("pointerdown", down);
    documentRoot.addEventListener("pointermove", move);
    documentRoot.addEventListener("pointerup", finish);
    documentRoot.addEventListener("pointercancel", finish);
    return () => {
      delete documentRoot.dataset.cfCaptureMode;
      documentRoot.removeEventListener("pointerdown", down);
      documentRoot.removeEventListener("pointermove", move);
      documentRoot.removeEventListener("pointerup", finish);
      documentRoot.removeEventListener("pointercancel", finish);
      regionDraftRef.current = null;
      setRegionDraft(null);
    };
  }, [captureMode, documentRoot, notes.length]);

  // Held-button tracking lives outside the gesture effect, so a mode change
  // mid-press cannot leave it stale. Capture on window runs before every
  // other pointer listener, so a press cancels a pin that is about to fire.
  useEffect(() => {
    const press = (event: PointerEvent): void => {
      if (event.button !== 0) return;
      pointerHeldRef.current = true;
      pressTargetRef.current = event.target instanceof Element ? event.target : null;
      clearTimeout(selectionPinTimerRef.current);
    };
    const release = (): void => {
      pointerHeldRef.current = false;
    };
    window.addEventListener("pointerdown", press, { capture: true });
    window.addEventListener("pointerup", release, { capture: true });
    window.addEventListener("pointercancel", release, { capture: true });
    window.addEventListener("blur", release);
    return () => {
      window.removeEventListener("pointerdown", press, { capture: true });
      window.removeEventListener("pointerup", release, { capture: true });
      window.removeEventListener("pointercancel", release, { capture: true });
      window.removeEventListener("blur", release);
    };
  }, []);

  /* ─── Pass10 default gestures while Comment is armed (no tool forced) ───
   * Prose (textual, no Shift): native selection only — never start a marquee.
   * Diagram / empty: drag draws a region. Shift+drag forces region anywhere.
   * Priority on release: text selection > deliberate region > element click.
   */
  // Restore pointer listeners with the composer close, before the next drag.
  useLayoutEffect(() => {
    if (!commentMode || captureMode || busy || composerOpen) return undefined;

    shiftRef.current = false;
    const onSelection = (): void => {
      clearTimeout(selectionPinTimerRef.current);
      if (!commentModeRef.current || captureModeRef.current) return;
      const drag = dragGestureRef.current;
      if (drag && !drag.proseOnly && drag.region) return;
      const selected = captureSelection(documentRoot);
      if (!selected?.selector) return;
      if (selected.selector.exact.length > config.review_limits.max_selector_utf16) {
        selectionTooLong();
        return;
      }
      setHintMode("text");
      // A press pins on release (onPointerUp), never mid-gesture: a float
      // opened under a held drag takes the rest of the drag (TSK-160).
      if (pointerHeldRef.current || dragGestureRef.current) return;
      selectionPinTimerRef.current = setTimeout(() => {
        // A composer opened since the selection (the Add text tool) owns it.
        if (!commentModeRef.current || captureModeRef.current || composerOpenRef.current) return;
        if (pointerHeldRef.current) return;
        const live = captureSelection(documentRoot);
        const selection = window.getSelection();
        if (!live?.selector || live.selector.exact.length > config.review_limits.max_selector_utf16 || selection?.rangeCount !== 1) return;
        const identity = JSON.stringify([live.blockId, live.selector]);
        if (identity === lastPinnedSelectionRef.current) return;
        lastPinnedSelectionRef.current = identity;
        const rect = selection.getRangeAt(0).getBoundingClientRect();
        const cx = rect.left + rect.width / 2 - 40;
        pinCaptureRef.current(live, cx, rect.bottom, { openComposer: false, lineTop: rect.top });
      }, 160);
    };

    const onShift = (event: KeyboardEvent): void => {
      // Focus moves on the keydown, so the blur comes before the keyup.
      if (event.key === "Tab") tabbing = event.type === "keydown";
      if (event.key !== "Shift") return;
      shiftRef.current = event.type === "keydown";
      if (commentModeRef.current && !dragGestureRef.current) {
        setHintMode(shiftRef.current ? "region" : "element");
      }
    };

    const onPointerDown = (event: PointerEvent): void => {
      if (event.button !== 0 || !(event.target instanceof Element)) return;
      if (!documentRoot.contains(event.target)) return;
      if (event.target.closest(".cf-marker, .cf-marker-layer")) return;
      // A form's controls are review targets while commenting; the form
      // runtime keeps the gesture from changing them (SPC-014 B6).
      if (event.target.closest("button, a, input, textarea, select") && !event.target.closest("[data-cf-form], [role=tab]")) return;
      let releasedText = false;
      if (pendingPinRef.current) {
        releasedText = capturedSelectionCovers(pendingPinRef.current, event.clientX, event.clientY);
        releaseCapturedSelection(pendingPinRef.current);
        setPendingPin(null);
        lastPinnedSelectionRef.current = "";
        setHotSel(null);
      }
      regionDraftRef.current = null;
      setRegionDraft(null);
      const shift = shiftRef.current || event.shiftKey;
      const textual = isTextualTarget(event.target) && !shift;
      if (textual) { setHintMode("text"); clearHot(); }
      else if (shift) setHintMode("region");
      else setHintMode(annotatableAncestor(documentRoot, event.target) ? "element" : "region");
      dragGestureRef.current = {
        x0: event.clientX,
        y0: event.clientY,
        moved: false,
        region: false,
        forceRegion: shift,
        proseOnly: textual,
        releasedText,
      };
    };

    let tabbing = false;
    const pinPart = (captured: CapturedTarget, element: Element, x: number, y: number): void => {
      setHintMode("element");
      setHot(null);
      setHotSel(element);
      pinCapture(captured, x, y, { openComposer: false, element });
    };
    const pinAt = (target: Element | null, x: number, y: number): void => {
      const point = { x, y };
      const resolved = target && annotatableAncestor(documentRoot, target, point);
      const captured = target && resolved && captureElement(documentRoot, target, point);
      if (captured && resolved) pinPart(captured, resolved, x, y);
    };

    const onPointerMove = (event: PointerEvent): void => {
      const g = dragGestureRef.current;
      if (!g) {
        // Idle-armed hover: text cursor over prose, candidate outline elsewhere.
        if (pendingPinRef.current || composerOpenRef.current) return;
        const target = event.target instanceof Element ? event.target : null;
        if (!target || !documentRoot.contains(target) || target.closest(".cf-marker, .cf-marker-layer")) {
          setHot(null);
          return;
        }
        const textual = isTextualTarget(target) && !shiftRef.current;
        documentRoot.dataset.cfCursor = textual ? "text" : "cross";
        // SVG words are selectable and still name the part they label, so
        // hover shows the part a click would pin.
        const drawing = target instanceof SVGElement || target.closest("[data-cf-review-text-base]") !== null;
        const point = { x: event.clientX, y: event.clientY };
        const candidate = textual && !drawing ? null : annotatableAncestor(documentRoot, target, point);
        setHot(candidate);
        if (textual) setHintMode("text");
        else if (shiftRef.current) setHintMode("region");
        else setHintMode(candidate ? "element" : "region");
        return;
      }
      if (g.proseOnly) return;
      const w = Math.abs(event.clientX - g.x0);
      const h = Math.abs(event.clientY - g.y0);
      if (w > 5 || h > 5) g.moved = true;
      const force = g.forceRegion || shiftRef.current || event.shiftKey;
      const marquee = force ? w > 10 || h > 10 : (w >= 28 && h >= 28) || w > 14 || h > 14;
      if (marquee) {
        // Non-prose marquee: never leave a stray selection behind (diagram
        // <text> labels select as the pointer crosses them).
        window.getSelection()?.removeAllRanges();
        g.region = true;
        setHintMode("region");
        setHot(null);
        // Draft is stored in document coordinates so the persistent marquee
        // scrolls with the content it covers.
        const root = documentRoot.getBoundingClientRect();
        const draft = {
          start: { x: g.x0 - root.left, y: g.y0 - root.top },
          current: { x: event.clientX - root.left, y: event.clientY - root.top },
        };
        regionDraftRef.current = draft;
        setRegionDraft(draft);
      }
    };

    const onPointerUp = (event: PointerEvent): void => {
      const g = dragGestureRef.current;
      dragGestureRef.current = null;
      if (!g) {
        // An untracked press pins its selection on release too: one begun in
        // the page margin, on a link inside the review text, or before this
        // effect was installed (just after the composer closed). A press on
        // the chrome's own controls does not.
        const start = pressTargetRef.current;
        if (start && (documentRoot.contains(start) || !start.closest(PRESS_OWNERS))) onSelection();
        return;
      }
      const w = Math.abs(event.clientX - g.x0);
      const h = Math.abs(event.clientY - g.y0);
      const dist = Math.hypot(w, h);
      // The gesture decides, not the side effect: a marquee begun off prose is
      // a region even if it swept across a label on the way.
      const regionGesture = !g.proseOnly && g.region && ((w >= 20 && h >= 20) || (g.forceRegion && dist > 16));

      if (regionGesture) {
        window.getSelection()?.removeAllRanges();
        // The browser still sends a click when the box ends on the element it
        // began on; on a disclosure summary that click would open it and move
        // the area just marked. A drawn box activates nothing.
        const swallow = (click: MouseEvent): void => {
          click.preventDefault();
          click.stopPropagation();
        };
        window.addEventListener("click", swallow, { capture: true, once: true });
        setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
        const captured = captureRegion(documentRoot, { x: g.x0, y: g.y0 }, { x: event.clientX, y: event.clientY });
        if (captured) {
          // Keep the marquee visible under the float/composer — it shows what
          // the pending region note covers. Cleared on save, cancel, or Esc.
          setHintMode("region");
          pinCapture(captured, event.clientX, event.clientY, { openComposer: false });
        } else {
          regionDraftRef.current = null;
          setRegionDraft(null);
        }
        return;
      }
      regionDraftRef.current = null;
      setRegionDraft(null);

      // Text selection wins — the selectionchange pin already owns the float.
      const sel = window.getSelection();
      // Any selection the review text can hold pins, one character included.
      if (sel && !sel.isCollapsed && captureSelection(documentRoot)?.selector) {
        // The drag has ended, so the settled selection pins now.
        onSelection();
        return;
      }
      if (sel && !sel.isCollapsed && String(sel).trim().length >= 2) {
        // A selection spanning separate text roots falls back to the part
        // where it began, rather than silently losing the gesture.
        const node = sel.anchorNode;
        const anchor = node instanceof Element ? node : node?.parentElement ?? null;
        sel.removeAllRanges();
        const labelled = anchor && documentRoot.contains(anchor) ? resolveTarget(documentRoot, anchor) : null;
        const pinned = labelled ? captureResolution(labelled) : null;
        if (!labelled || !pinned) {
          setStatus("That selection cannot take a note. Select text inside one review block, or click the part.");
          return;
        }
        pinPart(pinned, labelled.element, event.clientX, event.clientY);
        return;
      }

      // A click on the captured highlight only dismisses its text pin.
      // Pointerdown cleared the range, so the browser placed a caret here.
      // The painted glyph boxes decide (TSK-096): a click past the last
      // glyph, even in the same line box, pins the element under it.
      if (g.releasedText) {
        setHot(null);
        return;
      }

      // Abandoned non-region drag
      if (!g.proseOnly && dist > 22) {
        setHot(null);
        return;
      }

      // Click → element pin on the block under the pointer
      const under = document.elementFromPoint(event.clientX, event.clientY);
      const target =
        (under && documentRoot.contains(under) && !under.closest(".cf-marker, .cf-marker-layer") ? under : null) ??
        (event.target instanceof Element ? event.target : null);
      if (!target || target.closest(".cf-marker, .cf-marker-layer")) return;
      pinAt(target, event.clientX, event.clientY);
    };

    // An image's native drag would take the pointer (dragstart, then
    // pointercancel), so a box drawn over it never pinned and its marquee
    // stayed behind (QA defect 1). While commenting, the gesture is ours.
    const onDragStart = (event: DragEvent): void => {
      if (event.target instanceof Element && event.target.closest("img, video, a")) event.preventDefault();
    };
    const onPointerCancel = (): void => {
      dragGestureRef.current = null;
      regionDraftRef.current = null;
      setRegionDraft(null);
      // A cancelled or abandoned drag has no release to pin its selection.
      onSelection();
      // The browser can route a press into an embedded frame by the hit
      // areas of an earlier picture, after the frame left hit-testing, for
      // longer on a slow machine. The page then sees no press, only its window
      // losing focus to the frame, which is the active element by the next
      // task. That counts as a press on the figure holding the frame; a Tab
      // into the frame (onShift notes it), a switch to another window, or a
      // Comment mode left meanwhile does not. Focus comes back, so Escape and
      // the next press reach the page. A drag begun in the frame then gives
      // the figure's chip, not an area; Escape removes it.
      const byKey = tabbing;
      setTimeout(() => {
        const frame = document.activeElement as Element;
        if (byKey || !commentModeRef.current || captureModeRef.current || !document.hasFocus() || frame?.tagName != "IFRAME" || !documentRoot.contains(frame)) return;
        const b = frame.getBoundingClientRect();
        focus();
        pinAt(frame.parentElement, (b.left + b.right) / 2, (b.top + b.bottom) / 2);
      });
    };
    document.addEventListener("selectionchange", onSelection);
    documentRoot.addEventListener("dragstart", onDragStart);
    window.addEventListener("pointercancel", onPointerCancel);
    // A release outside the window never arrives; leaving the window ends
    // the gesture so the next selection can pin.
    window.addEventListener("blur", onPointerCancel);
    document.addEventListener("keydown", onShift);
    document.addEventListener("keyup", onShift);
    documentRoot.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    return () => {
      clearTimeout(selectionPinTimerRef.current);
      dragGestureRef.current = null;
      document.removeEventListener("selectionchange", onSelection);
      documentRoot.removeEventListener("dragstart", onDragStart);
      window.removeEventListener("pointercancel", onPointerCancel);
      window.removeEventListener("blur", onPointerCancel);
      document.removeEventListener("keydown", onShift);
      document.removeEventListener("keyup", onShift);
      documentRoot.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      setHot(null);
    };
  }, [busy, captureMode, commentMode, composerOpen, config.review_limits.max_selector_utf16, documentRoot]);

  // A phone sheet changes document padding even when its outer size stays
  // constant, so ResizeObserver alone cannot notice the moved anchors.
  useLayoutEffect(() => setMarkerEpoch(value => value + 1), [railVisible]);

  // Markers hold document coordinates; anything that reflows the document
  // (viewport resize, type scale, rail open) must re-measure their anchors.
  useEffect(() => {
    let raf = 0;
    const refresh = (): void => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => setMarkerEpoch((v) => v + 1));
    };
    addEventListener("resize", refresh, { passive: true });
    const observer = "ResizeObserver" in globalThis ? new ResizeObserver(refresh) : null;
    observer?.observe(documentRoot);
    return () => {
      cancelAnimationFrame(raf);
      removeEventListener("resize", refresh);
      observer?.disconnect();
    };
  }, [documentRoot]);

  useLayoutEffect(() => {
    if (composerOpen) composerTextRef.current?.focus({ preventScroll: true });
  }, [composerOpen]);

  // A pin that is dropped without a note (Escape, the chip's esc, a click on
  // its own highlight) takes its "Captured:" status with it, so the rail never
  // names a pin that is gone. Before paint, so the two never show together.
  useLayoutEffect(() => {
    if (pendingPin) return;
    setStatus((current) => (current.startsWith("Captured: ") ? (commentModeRef.current ? commentInstruction() : "Ready for review.") : current));
  }, [pendingPin]);

  function selectionTooLong(): void {
    setStatus(`Selected text is too long. Select at most ${config.review_limits.max_selector_utf16} characters.`);
  }

  /* ─── Pin → float → composer (qualified Comment flow) ─── */
  function pinCapture(captured: CapturedTarget, clientX: number, clientY: number, opts?: PinOptions): void {
    if (submittingRef.current) {
      setStatus("Still sending. Add the note when it is done.");
      return;
    }
    if (syncRef.current?.readOnly) return;
    if (heldByEditor()) return;
    if (notesCountRef.current >= config.review_limits.max_notes) {
      setStatus(noteLimitMessage(config.review_limits.max_notes));
      if (!commentModeRef.current) armComment(true);
      return;
    }
    if (!commentModeRef.current) armComment(true);
    else if (!sheetLayout()) setPanelOpen(true);
    // A capture on the document collapses the phone sheet so the captured
    // words stay in view; a whole-document note keeps it, beside its button.
    if (targetKindOf(captured) !== "document") setSheetExpanded(false);
    clearHot();
    // The chip is placed off the pinned part's box: the element, or the
    // selected text.
    const selection = captured.selector ? getSelection() : null;
    const targetRect = opts?.targetRect ?? opts?.element?.getBoundingClientRect()
      ?? (captured.region_selector && targetKindOf(captured) !== "document" ? resolveRegion(documentRoot, captured.region_selector) : null)
      ?? (selection?.rangeCount ? selection.getRangeAt(0).getBoundingClientRect() : undefined);
    setPendingPin({
      captured,
      clientX,
      clientY,
      ...(targetRect ? { targetRect } : {}),
      ...(opts?.element ? { element: opts.element } : {}),
      ...(opts?.lineTop !== undefined ? { lineTop: opts.lineTop } : {}),
    });
    setComposerBody("");
    setDiscardPrompt(null);
    setEditingId(null);
    // Default open composer (tools + a11y). Gestures pass openComposer:false for float-first.
    setComposerOpen(opts?.openComposer !== false);
    setStatus(`Captured: ${captured.summary}`);
  }
  pinCaptureRef.current = pinCapture;

  function openComposerFromFloat(): void {
    if (!pendingPin || submittingRef.current || syncRef.current?.readOnly) return;
    setComposerOpen(true);
  }

  async function saveComposer(): Promise<void> {
    if (submittingRef.current || syncRef.current?.readOnly) return;
    const pin = editingId ? null : pendingPin;
    // A second press while the picture is made would save the note twice.
    if (pin && savesRef.current.has(pin)) return;
    const saving = storeNote();
    if (!pin) return saving;
    savesRef.current.set(pin, saving);
    try {
      await saving;
    } finally {
      savesRef.current.delete(pin);
    }
  }

  async function storeNote(): Promise<void> {
    const body = composerBody.trim();
    if (!body) {
      setStatus("Write a note before saving.");
      return;
    }
    if (body.length > config.review_limits.max_text_utf16) {
      setStatus(`Each note is limited to ${config.review_limits.max_text_utf16} characters.`);
      return;
    }
    if (editingId) {
      setNotes((current) => current.map((n) => (n.client_id === editingId ? { ...n, body } : n)));
      setStatus("Note updated.");
    } else if (pendingPin) {
      const c = pendingPin.captured;
      const clientId = crypto.randomUUID();
      // Text markers park at the selection's height within the anchor block —
      // remember the fraction so re-measures keep pointing at the right line.
      if (c.selector) {
        const block = documentRoot.querySelector<HTMLElement>(`[data-cf-block-id="${CSS.escape(c.blockId)}"]`);
        const rect = block?.getBoundingClientRect();
        const lineY = pendingPin.lineTop ?? pendingPin.clientY;
        const ay = rect && rect.height > 0 ? Math.min(1, Math.max(0, (lineY - rect.top) / rect.height)) : 0;
        markerMetaRef.current.set(clientId, { ay });
      }
      const excerptText = c.excerptText?.trim() || c.selector?.exact?.trim() || "";
      const words: PendingFeedback = {
        client_id: clientId,
        block_id: c.blockId,
        block_label: c.blockLabel,
        kind: "comment" as FeedbackKind,
        body,
        ...(c.selector ? { selector: c.selector } : {}),
        ...(c.element_selector ? { element_selector: c.element_selector } : {}),
        ...(c.entity_selector ? { entity_selector: c.entity_selector } : {}),
        ...(c.region_selector ? { region_selector: c.region_selector } : {}),
        target_summary: c.summary,
        ...(excerptText ? { excerpt: { text: excerptText } } : {}),
      };
      // A reload while the picture is made brings the note back without it.
      const save = { pin: pendingPin, note: words };
      setSaving((current) => [...current, save]);
      let excerptImage = null;
      let cropBox: EntitySelector["crop_box"] | null = null;
      try {
        if (c.region_selector) {
          const region = resolveRegion(documentRoot, c.region_selector);
          // A whole-document note shows what was on screen: the full page
          // squeezed into one crop was a sliver (QA defect 8).
          const box = region && targetKindOf(c) === "document" ? visiblePart(region) : region;
          if (box) excerptImage = await captureRectJpeg(documentRoot, box);
        } else if (c.element_selector) {
          const el = (c.entity_selector ? resolveEntity(documentRoot, c.blockId, c.entity_selector.entity_id) : null)
            ?? resolveElement(documentRoot, c.blockId, c.element_selector);
          // A drawing part is cropped with the thin-stroke padding (SPC-014 B4),
          // in its own drawing, and an entity note records that crop in the
          // drawing's user space.
          const owner = el instanceof SVGElement ? el.closest("svg") : null;
          const rect = el?.getBoundingClientRect();
          const box = rect && owner ? paddedRect(rect, entityCropPadding(owner, STROKE_PADDING_PX)) : rect;
          if (box && box.width >= 4 && box.height >= 4) {
            excerptImage = await captureRectJpeg(documentRoot, box, owner, { png: Boolean(c.entity_selector) });
            if (excerptImage && owner && c.entity_selector) cropBox = userSpaceBox(owner, box);
          }
        }
      } catch {
        // A picture that cannot be made never costs the note its words.
        excerptImage = null;
        cropBox = null;
      }
      const note: PendingFeedback = {
        ...words,
        ...(c.entity_selector && cropBox ? { entity_selector: { ...c.entity_selector, crop_box: cropBox } } : {}),
        ...(excerptImage ? { excerpt: { ...words.excerpt, image: excerptImage } } : {}),
      };
      // The ref takes the note now, not at the next render: a review that
      // waited for this save reads the ref as soon as the save ends.
      notesRef.current = [...notesRef.current, note];
      setSaving((current) => current.filter((item) => item !== save));
      setNotes((current) => [...current, note]);
      setStatus(`Note saved for ${c.summary.replace(/[.…]+$/u, "")}.`);
      // The reviewer can leave this editor while the picture is made. What
      // they opened since then is not this save's to close.
      if (pendingPinRef.current !== pendingPin) return;
      // Text changed since Save was pressed, emptied too, stays open as an edit of this note.
      if (composerTextRef.current && composerTextRef.current.value.trim() !== body) {
        editingIdRef.current = clientId;
        setEditingId(clientId);
        return;
      }
    }
    window.getSelection()?.removeAllRanges();
    closeComposer();
    // At once, as for the note: a review that waited for this save must not
    // take the closed editor for an open one.
    composerOpenRef.current = false;
    setPanelOpen(true);
    if (sheetLayout()) setSheetExpanded(true);
  }
  saveComposerRef.current = () => {
    void saveComposer();
  };

  /** Closes the editor and lets go of its target. Callers settle unsaved text first. */
  function closeComposer(): void {
    setDiscardPrompt(null);
    releaseCapturedSelection(pendingPinRef.current);
    setComposerOpen(false);
    setComposerBody("");
    setEditingId(null);
    setPendingPin(null);
    lastPinnedSelectionRef.current = "";
    clearHot();
    setRegionDraft(null);
    regionDraftRef.current = null;
  }

  /** The open editor holds words no note has: a new note with text, or an edit whose text differs from the saved note. */
  function editorHasUnsavedText(): boolean {
    if (!composerOpenRef.current) return false;
    const typed = composerTextRef.current?.value ?? "";
    return isUnsaved(typed, editingIdRef.current, notesRef.current);
  }

  function requestCancelComposer(): void {
    if (submittingRef.current || syncRef.current?.readOnly) return;
    // Ask only when typed words would be lost.
    if (editorHasUnsavedText()) setDiscardPrompt("Discard this unsaved note?");
    else closeComposer();
  }

  /** True while the editor holds unsaved text, and says so in the editor: nothing may close or replace it then. */
  function heldByEditor(): boolean {
    if (!editorHasUnsavedText()) return false;
    setDiscardPrompt("This note is not saved yet.");
    composerTextRef.current?.focus();
    return true;
  }

  function removeNote(id: string): void {
    if (submittingRef.current || syncRef.current?.readOnly) return;
    const index = notesRef.current.findIndex(note => note.client_id === id);
    if (index < 0) return;
    const note = notesRef.current[index]!;
    // The note's open editor goes with it, and Undo brings back the text it held.
    const open = editingIdRef.current === id;
    setRemoved((current) => [...current, { note: { ...note, body: (open && composerTextRef.current?.value.trim()) || note.body }, index }]);
    if (open) closeComposer();
    setNotes(current => current.filter(note => note.client_id !== id));
    setStatus("Note removed. Undo is available.");
  }

  function openNoteEditor(note: PendingFeedback, at?: { x: number; y: number }): void {
    if (submittingRef.current || syncRef.current?.readOnly || heldByEditor()) return;
    editAtRef.current = at ?? null;
    setDiscardPrompt(null);
    setEditingId(note.client_id);
    setComposerBody(note.body);
    setPendingPin(null);
    setComposerOpen(true);
    if (!sheetLayout()) setPanelOpen(true);
  }

  /* ─── Tool helpers (secondary path; selection captured on pointerdown so click does not clear it) ─── */
  const stashSelection = (): void => {
    const selected = captureSelection(documentRoot);
    toolbarSelectionRef.current = selected?.selector && selected.selector.exact.length <= config.review_limits.max_selector_utf16
      ? selected : null;
  };
  const addNoteFromSelection = (): void => {
    if (locked) return;
    if (!commentMode) armComment(true);
    const selected = toolbarSelectionRef.current ?? captureSelection(documentRoot);
    toolbarSelectionRef.current = null;
    if (!selected?.selector) {
      setStatus("Select text inside one reviewable block, then add a note.");
      return;
    }
    if (selected.selector.exact.length > config.review_limits.max_selector_utf16) {
      selectionTooLong();
      return;
    }
    setHintMode("text");
    // Tools path opens composer directly (selection would be lost after button focus).
    pinCapture(selected, 80, 120, { openComposer: true });
  };

  // Every field check a review must pass before it is sent, in one place:
  // Submit and End review both use it, so neither can fail silently.
  type ReviewProblem =
    | { readonly field: "verdict" | "instruction" | "size"; readonly message: string }
    | { readonly field: "note"; readonly message: string; readonly note: PendingFeedback };
  const reviewProblem = (): ReviewProblem | null => {
    if (!verdict) return { field: "verdict", message: "Choose a verdict first." };
    if (verdict === "approve_with_notes" && !notesRef.current.length) return { field: "verdict", message: "Add a note, or choose another verdict." };
    const empty = notesRef.current.find((note) => !note.body.trim());
    if (empty) return { field: "note", message: "Write each draft note before submitting the review.", note: empty };
    const limit = config.review_limits.max_text_utf16;
    const long = notesRef.current.find((note) => note.body.trim().length > limit);
    if (long) return { field: "note", message: `Each note is limited to ${limit} characters.`, note: long };
    if (verdict === "request_changes" && !instruction.trim()) return { field: "instruction", message: "Write the change you require." };
    if (instruction.length > limit) return { field: "instruction", message: `The review summary is limited to ${limit} characters.` };
    // Pictures can be made smaller or left out, words cannot: a review whose
    // words alone pass the request limit can never be sent as it is.
    const words = jsonBytes({
      event_id: "00000000-0000-0000-0000-000000000000",
      session_id: config.session_id,
      revision: config.revision,
      verdict,
      notes: notesRef.current.map(({ target_summary: _s, ...note }) => withoutPicture(note)),
      ...(instruction.trim() ? { instruction: instruction.trim() } : {}),
    });
    if (words > config.review_limits.max_payload_bytes) return { field: "size", message: tooLarge(words, config.review_limits.max_payload_bytes) };
    return null;
  };
  // Shows a problem where it can be fixed: the notes open, the failing field
  // carries the message and takes focus, and nothing is sent or ended.
  const showReviewProblem = (problem: ReviewProblem): void => {
    if (!commentModeRef.current) armComment(true);
    setPanelOpen(true);
    setSheetExpanded(true);
    setStatus(`${problem.message} The review stays open.`);
    if (problem.field === "size") {
      // The size is no single field's fault: the message stays on screen
      // until dismissed, as a refused send does, over the opened notes.
      showToast(`${problem.message} The review stays open.`, { sticky: true });
      return;
    }
    if (problem.field === "note") {
      openNoteEditor(problem.note);
      return;
    }
    if (problem.field === "verdict") setVerdictError(problem.message);
    else setInstructionError(problem.message);
    const id = problem.field === "verdict" ? "cf-review-verdict" : "cf-review-instruction";
    requestAnimationFrame(() => document.getElementById(id)?.focus());
  };

  // Waits until every note being saved is in the list, with its picture or
  // without one. The review is held meanwhile, so a second press does nothing.
  const waitForSaves = async (): Promise<void> => {
    hold(true);
    setStatus("Waiting for your note to be saved…");
    try {
      await Promise.all(savesRef.current.values());
    } finally {
      hold(false);
    }
  };

  // Resolves true once the service has received the review.
  const submitReview = async (): Promise<boolean> => {
    if (submittingRef.current) return false;
    if (savesRef.current.size) await waitForSaves();
    if (heldByEditor()) return false;
    const problem = reviewProblem();
    if (problem || !verdict) {
      if (problem) showReviewProblem(problem);
      return false;
    }
    return sendReview();
  };

  // Submit names a form answer the review does not carry, and waits for an answer (A2).
  const submitFromButton = async (): Promise<void> => {
    if (submittingRef.current) return;
    if (savesRef.current.size) await waitForSaves();
    if (heldByEditor()) return;
    const unsentForms = unsentFormAnswers();
    if (unsentForms.length && !reviewProblem() && verdict && !window.confirm(submitQuestion(unsentForms))) return;
    await submitReview();
  };

  const sendReview = async (): Promise<boolean> => {
    // A read-only window sends nothing: its words may differ from the draft.
    if (!verdict || syncRef.current!.readOnly) return false;
    const chosen: ReviewVerdict = verdict;
    // What this review carries: exactly these notes and this instruction.
    const sentNotes = notesRef.current;
    const sentInstruction = instruction;
    const normalizedNotes = sentNotes.map(({ target_summary: _s, ...note }) => ({ ...note, body: note.body.trim() }));
    // The guard and the disabled controls come before the first await, so
    // nothing is edited or sent twice while the crops are fitted (C071-1).
    hold(true);
    try {
      const payloadOf = (list: readonly (typeof normalizedNotes)[number][]) => ({
        session_id: config.session_id,
        revision: config.revision,
        verdict: chosen,
        notes: [...list],
        ...(sentInstruction.trim() ? { instruction: sentInstruction.trim() } : {}),
      });
      // Crops share what the notes leave of the body limit (QA defect 3): a
      // crop is made smaller, or left out, and no note is lost.
      const requestBytes = (list: readonly (typeof normalizedNotes)[number][]): number =>
        jsonBytes({ event_id: crypto.randomUUID(), ...payloadOf(list) });
      setStatus("Preparing the review…");
      const fitted = await fitCrops(normalizedNotes, config.review_limits.max_payload_bytes, requestBytes);
      const payload = payloadOf(fitted.notes);
      const pictures = (count: number, change: string): string => (count ? `${count} ${count === 1 ? "picture was" : "pictures were"} ${change}` : "");
      const fitting = [pictures(fitted.reduced, "made smaller"), pictures(fitted.dropped, "left out")].filter(Boolean).join(" and ");
      const cropNotice = fitting && ` To fit the review limit, ${fitting}; every note was kept.`;
      // The revision and the words make it the same review: a reload drops the
      // pictures, and a second try after it must carry the number of the first.
      // The stored draft belongs to one session, so its number does too.
      const fingerprint = reviewFingerprint(config.revision, chosen, sentInstruction, sentNotes);
      const eventId = attempt?.fingerprint === fingerprint ? attempt.eventId : crypto.randomUUID();
      setAttempt({ fingerprint, eventId });
      // The send id is in the saved draft before the review goes (4): the
      // service takes that draft away in the same step as it stores the
      // review, so a lost answer never brings the words back to send twice.
      const sync = syncRef.current!;
      if (serviceRef.current && shownDraftRef.current) {
        sync.schedule({ ...shownDraftRef.current, attempt: { fingerprint, eventId } });
        await sync.flush();
        if (sync.readOnly) return false;
        // The send id did not reach the service: sending now could bring the
        // words back to be sent twice. Nothing is sent and the words stay.
        // A draft too large to save is sent all the same, as before: it can
        // never be saved, and its event id still makes a resend a duplicate.
        if (sync.state === "failed") {
          announceNotice("The review could not be saved, so it was not sent. Your words are kept here. Press Submit review to try again.");
          return false;
        }
      }
      const request: ReviewRequest = { event_id: eventId, writer: currentWriter(), ...payload };
      const size = jsonBytes(request);
      if (size > config.review_limits.max_payload_bytes) {
        showReviewProblem({ field: "size", message: tooLarge(size, config.review_limits.max_payload_bytes) });
        return false;
      }
      setStatus("Submitting review…");
      let duplicate = true;
      try {
        const reply = await postJson<ReviewResponse>("/app/api/reviews", request);
        duplicate = reply.state === "duplicate";
        // Storing the review took its saved draft and bumped the draft version
        // on disk; keep DraftSync on that version so the clearing save after
        // Submit (and any later edit) does not hit 409 Conflict.
        if (typeof reply.draft_version === "number") sync.advanceVersion(reply.draft_version);
      } catch (error) {
        const refused = error instanceof PresentRequestError && error.status >= 400;
        // The service has these words under this number, with other pictures.
        const known = refused && error.message.includes(`${eventId} was reused with different content`);
        if (refused && !known) throw error;
        // After a reload the draft has no picture, so the service has all of
        // it: the review was received. It does not say which pictures it has,
        // so a draft with one stays, and goes as a new review. Without a
        // refusal the answer was lost, and the review may be stored or not.
        if (!known || sentNotes.some((note) => note.excerpt?.image)) {
          if (known) setAttempt(null);
          announceNotice(`${known ? "An earlier version of this review was received" : "Receipt could not be confirmed"}. Your draft is kept; submit it again.`);
          return false;
        }
      }
      // Only what was sent is cleared, and the notes in Undo; those that Edit
      // here kept aside stay as long as their block does.
      dropSent({ notes: sentNotes, instruction: sentInstruction, verdict: chosen, attempt: { fingerprint, eventId }, removed: notSavedBlock ? [] : removed });
      // What was sent leaves the stored draft at once, not after the pause,
      // so a review opened again never shows a note that was just sent.
      void sync.flush();
      setHistoryOpen(true);
      documentRoot.dispatchEvent(new CustomEvent(THREAD_EVENT));
      const confirmation = `${duplicate ? "Review already received" : "Review received"}.${cropNotice}`;
      setStatus(confirmation);
      setSentCount((count) => count + 1);
      // The card and the newest sent review sit at the top of the panel.
      requestAnimationFrame(() => bodyRef.current?.scrollTo({ top: 0 }));
      setSentReview(`Review sent: ${sentNotes.length} ${sentNotes.length === 1 ? "note" : "notes"} · ${verdictWords(chosen)}.`);
      setToast(null);
      return true;
    } catch (error) {
      // Another window took the writing meanwhile: nothing was stored (3).
      if (isOtherWindow(error)) {
        syncRef.current?.standAside();
        return false;
      }
      // SPC-014 I3: a refused review names its reason; the pending notes stay
      // for every refusal, so the reviewer can correct and resend them.
      const { closed, reason } = refusalOf(error);
      if (closed) closeSession(false);
      announceNotice(`Review was not submitted: ${reason} Your draft notes are unchanged.`);
      return false;
    } finally {
      hold(false);
    }
  };

  // End review: draft notes go first, as a review; only once the service has
  // them is the session closed, so ending never loses a note. The service then
  // quits this browser, as `codeflow present close` does.
  // `withoutBlock`: the reviewer chose "End without this text" after the
  // block "Not saved from this window" could not be saved; already asked.
  const endReview = async (withoutBlock = false): Promise<void> => {
    if (submittingRef.current || closedRef.current || syncRef.current!.readOnly) return;
    if (savesRef.current.size) {
      await waitForSaves();
      // The session can close while the page waits.
      if (closedRef.current) return;
    }
    // An open note with words is named in its editor, and nothing ends.
    if (heldByEditor()) return;
    const queued = notesRef.current.length;
    // A chosen verdict is part of the review as a note is: it is sent, and
    // the service has it, before the session ends.
    const sending = queued > 0 || instruction.trim() !== "" || verdict !== "";
    // End review checks the review before it asks to end: it never sends a
    // verdict the reviewer did not choose or a review that would be refused.
    // A problem opens the notes at the failing field and keeps the session.
    if (sending) {
      const problem = reviewProblem();
      if (problem) {
        showReviewProblem(problem);
        return;
      }
    }
    // A form answer on its way gets its receipt first (R6); one still
    // without a receipt after the wait is named.
    if (sendingFormAnswers().length) {
      hold(true);
      setStatus("Waiting for your form answers to be stored…");
      try {
        await waitForFormSends(FORM_SEND_WAIT_MS);
      } finally {
        hold(false);
      }
      if (closedRef.current) return;
    }
    // Each part that would not be sent is named, and ending waits for an
    // answer: an entered answer, one still on its way, and one to a question
    // that changed or is gone (R7). Notes the reviewer removed are not named.
    const unsentForms = unsentFormAnswers();
    const sendingForms = sendingFormAnswers();
    // P2: a form on this page whose question changed counts as gone too.
    const goneForms = [...new Set([...Object.entries(forms).filter(([key]) => !hasForm(key)).map(([, form]) => form.label), ...changedFormAnswers()])];
    // "End without this text" drops only the block it stands beside: when
    // anything else is unsent by then, the usual question comes first.
    const otherUnsent = sending || unsentForms.length > 0 || sendingForms.length > 0 || goneForms.length > 0;
    const keepBlock = Boolean(notSavedBlock) && !withoutBlock;
    if ((!withoutBlock || otherUnsent)
      && !window.confirm(endQuestion(queued, instruction.trim() !== "", verdict, verdictCleared, unsentForms, sendingForms, goneForms, keepBlock))) return;
    if (sending && !await submitReview()) return;
    hold(true);
    try {
      // Everything else was sent; ending without the answers it named is the
      // reviewer's choice, so the stored draft goes (A3). The block "Not
      // saved from this window" stays with the review until it is closed:
      // `present show` opens the review again with it.
      const sync = syncRef.current!;
      if (serviceRef.current && (unsentForms.length || goneForms.length)) {
        sync.schedule(keepBlock ? { revision: config.revision, notes: [], verdict: "", instruction: "", notSaved, notSavedForms, removed } : null);
      }
      if (serviceRef.current) await sync.flush();
      // The block must be in the service before the browser goes: once the
      // review ends, `present show` brings back only what was saved. When it
      // could not be saved, nothing ends; the reviewer copies the text or
      // chooses to end without it.
      if (keepBlock && (!serviceRef.current || sync.unsaved)) {
        setEndBlocked(true);
        announceNotice(END_BLOCKED_TEXT);
        return;
      }
      setEndBlocked(false);
      setStatus("Ending the review…");
      await postJson<{ state: string }>("/app/api/session/end", { writer: currentWriter() });
      closeSession(false);
      announceNotice("Review ended. This window closes now.");
    } catch (error) {
      // Another window took the writing meanwhile: the review stays open (3).
      if (isOtherWindow(error)) {
        syncRef.current?.standAside();
        return;
      }
      const { closed, reason } = refusalOf(error);
      if (closed) closeSession(true);
      else announceNotice(`The review was not ended: ${reason}`);
    } finally {
      hold(false);
    }
  };

  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === "Escape") {
        // Ladder: settings → composer → float → capture tool → exit Comment.
        if (settingsOpenRef.current) {
          event.preventDefault();
          setSettingsOpen(false);
          return;
        }
        if (composerOpenRef.current) {
          event.preventDefault();
          requestCancelComposer();
          return;
        }
        if (pendingPinRef.current) {
          event.preventDefault();
          if (!submittingRef.current && !syncRef.current?.readOnly) {
            closeComposer();
            pendingPinRef.current = null;
          }
          return;
        }
        if (captureModeRef.current) {
          event.preventDefault();
          setCaptureMode(null);
          captureModeRef.current = null;
          setHintMode("element");
          return;
        }
        if (isEditable(event.target)) return;
        if (commentModeRef.current) {
          event.preventDefault();
          armComment(false);
          document.getElementById("cf-comment-toggle")?.focus();
        }
        return;
      }
      // "Select enclosing" for a pin made by pointer or touch: climb to the
      // entity around the pinned part, then the block.
      const pinned = pendingPinRef.current;
      if (event.key === "Enter" && event.shiftKey && !composerOpenRef.current && pinned?.element && !isEditable(event.target)) {
        event.preventDefault();
        const outer = enclosingTarget(documentRoot, pinned.element);
        const captured = outer ? captureResolution(outer) : null;
        if (!outer || !captured) return;
        setHotSel(outer.element);
        pinCaptureRef.current(captured, pinned.clientX, pinned.clientY, { openComposer: false, element: outer.element });
        return;
      }
      if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && composerOpenRef.current) {
        event.preventDefault();
        saveComposerRef.current();
        return;
      }
      if (isEditable(event.target) || !config.shortcuts_enabled) return;
      if ((event.key === "c" || event.key === "C") && !event.metaKey && !event.ctrlKey && !event.altKey) {
        event.preventDefault();
        armComment(!commentModeRef.current);
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [config.shortcuts_enabled]);

  function handleEvent(event: SessionEvent): void {
    // The panel names a sent review itself; the service's generic state
    // message would only repeat it ("Review state changed.").
    setEventMessage(event.kind === "feedback_state" ? null : event.message ?? null);
    documentRoot.dispatchEvent(new CustomEvent(THREAD_EVENT, {detail:event.kind}));
    // Forms keep their drafts in the page and show the notice themselves.
    if (event.kind === "revision") {
      const revision = Number(event.cursor.split(":", 1)[0]);
      if (!Number.isSafeInteger(revision) || revision <= config.revision) return;
      documentRoot.dispatchEvent(new CustomEvent<SessionEventDetail>(SESSION_EVENT, { detail: { kind: "revision", revision } }));
      announceNotice("A newer document revision is available. Finish or discard this review before reloading.");
    } else if (event.kind === "session_closed") {
      // The closure carries each form's answer as a reload renders it: the
      // forms bind to it before they latch closed.
      if (event.forms?.length) documentRoot.dispatchEvent(new CustomEvent<FormAnswersDetail>(FORM_ANSWERS_EVENT, { detail: event.forms }));
      closeSession(true);
    } else if ((event.kind === "answer_state" || event.kind === "thread") && event.answers?.length) {
      // Each form shows its own answer's delivery and acknowledgment.
      documentRoot.dispatchEvent(new CustomEvent<AnswerStateDetail>(ANSWER_STATE_EVENT, { detail: event.answers }));
    }
  }

  // The cleared verdict is named until a verdict is chosen or it is dismissed.
  const clearedNotice = (className: string) => (
    <div class={className} role="status" data-testid="verdict-cleared">
      <span>{VERDICT_CLEARED}</span>
      <button type="button" aria-label="Dismiss cleared verdict notice" onClick={() => setVerdictNotice(false)}>Dismiss</button>
    </div>
  );
  const dismissSent = <button type="button" aria-label="Dismiss sent confirmation" onClick={() => setSentReview(null)}>Dismiss</button>;

  return (
    <div class="cf-chrome-frame" data-commenting={commentMode ? "true" : "false"} data-rail={railVisible ? "open" : "closed"}>
      {commentMode && markerLayer
        ? createPortal(
            <>
              {regionDraft ? <div class="cf-region-draft" style={regionDraftStyle(regionDraft)} aria-hidden="true" /> : null}
              {/* A saved area keeps a faint outline while Comment is on, so its
                  extent stays visible after the marquee is gone. */}
              {notes.map((note) => {
                const outline = savedRegionStyle(documentRoot, note, markerEpoch);
                return outline ? <div key={`area-${note.client_id}`} class="cf-region-saved" data-testid="saved-area" style={outline} aria-hidden="true" /> : null;
              })}
              {notes.flatMap(note => {
                const root = documentRoot.getBoundingClientRect();
                const rectangles = note.selector ? resolveTextRanges(documentRoot, note.block_id, note.selector).flatMap(range => [...range.getClientRects()])
                  : note.element_selector ? [targetRect(documentRoot, note, markerEpoch)].filter((rect): rect is DOMRect => rect !== null) : [];
                return rectangles.map((rect, index) => <div key={`${note.client_id}-${index}`} class={note.selector ? "cf-saved-text" : "cf-saved-part"} data-testid={note.selector ? "saved-text" : "saved-part"}
                  style={`left:${rect.left - root.left}px;top:${rect.top - root.top}px;width:${rect.width}px;height:${rect.height}px`} aria-hidden="true" />);
              })}
              {pendingPin && targetKindOf(pendingPin.captured) !== "document" ? (() => {
                // The captured target stays marked from capture until the
                // note is saved: the words, the part or the area.
                const root = documentRoot.getBoundingClientRect();
                const c = pendingPin.captured;
                const place = (rect: DOMRect): string => `left:${rect.left - root.left}px;top:${rect.top - root.top}px;width:${rect.width}px;height:${rect.height}px`;
                if (c.selector) {
                  if (!composerOpen) return null;
                  return resolveTextRanges(documentRoot, c.blockId, c.selector).flatMap(range => [...range.getClientRects()])
                    .map((rect, index) => <div key={`pending-${index}`} class="cf-saved-text cf-pending-text" data-testid="pending-text" style={place(rect)} aria-hidden="true" />);
                }
                const rect = targetRect(documentRoot, { block_id: c.blockId, element_selector: c.element_selector, entity_selector: c.entity_selector, region_selector: c.region_selector } as unknown as PendingFeedback, markerEpoch);
                if (!rect) return null;
                const area = targetKindOf(c) === "region";
                return <div class={area ? "cf-region-saved cf-pending-area" : "cf-saved-part cf-pending-part"} data-testid={area ? "pending-area" : "pending-part"} style={place(rect)} aria-hidden="true" />;
              })() : null}
              {(() => {
                const spots = markerPlacements(documentRoot, notes, markerMetaRef.current, markerEpoch);
                return notes.map((note, index) => {
                const at = spots[index];
                if (!at) return null;
                const kind = targetKindOf(note);
                const label = kind === "document" ? kindLabels[kind] : `${kindLabels[kind]}: ${noteQuote(note)}`;
                return (
                  <button
                    key={note.client_id}
                    type="button"
                    class="cf-marker"
                    data-testid="note-marker"
                    style={`left:${at.left}px;top:${at.top}px;width:${at.width}px`}
                    aria-label={`Note ${index + 1}, ${label}`}
                    title={`#${index + 1} ${label}`}
                    onClick={(e) => openNoteEditor(note, { x: e.clientX, y: e.clientY })}
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                      <path d={SPEECH_PATH} />
                    </svg>
                    <span class="n">#{index + 1}</span>
                  </button>
                );
                });
              })()}
            </>,
            markerLayer,
          )
        : null}

      <a class="cf-skip-link" href="#cf-present-document">
        Skip to document
      </a>

      <header class="cf-topbar">
        {config.identity ? <img class="cf-project-identity" src={config.identity.src} alt={config.identity.alt} /> : <span class="cf-brand-mark" aria-hidden="true" />}
        <div class="cf-title-group">
          <span class="cf-kicker">Review document</span>
          <div class="cf-title-line"><strong>{config.title}</strong><span class="cf-revision">Revision {config.revision}</span></div>
        </div>
        <div class="cf-appearance" aria-label="Appearance">
          {/* Outside Comment the pins are hidden, so the count says the notes
              are drafts and opens Comment to show them again. */}
          {notes.length > 0 && !commentMode ? (
            <button type="button" class="cf-note-count-meta has cf-count-open" data-testid="note-count" title="Turn on Comment to show the draft notes and their pins"
              onClick={() => armComment(true)}>
              {notes.length} draft {notes.length === 1 ? "note" : "notes"} · Show
            </button>
          ) : (
            <span class={`cf-note-count-meta${notes.length > 0 ? " has" : ""}`} data-testid="note-count" hidden={notes.length === 0}>
              {notes.length} draft {notes.length === 1 ? "note" : "notes"}
            </span>
          )}
          {notes.length === 0 && sentCount > 0 ? (
            <button type="button" class="cf-sent-meta" data-testid="sent-count" title="Show the sent review under Earlier feedback"
              onClick={() => { setHistoryOpen(true); if (!commentModeRef.current) armComment(true); setPanelOpen(true); setSheetExpanded(true); }}>
              {sentCount === 1 ? "Review sent" : `${sentCount} reviews sent`}
            </button>
          ) : null}
          <button
            type="button"
            class="cf-settings-btn"
            data-testid="settings-btn"
            aria-label="Settings"
            title="Settings"
            aria-haspopup="dialog"
            aria-expanded={settingsOpen}
            aria-controls="cf-settings-panel"
            onClick={() => setSettingsOpen((open) => !open)}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="m10 3-1 3-3 1-2-1-2 4 2 2v3l-2 1 2 4 3-1 3 1 1 3h4l1-3 3-1 2 1 2-4-2-2v-3l2-1-2-4-3 1-3-1-1-3Z"/></svg>
          </button>
          <button
            id="cf-comment-toggle"
            class="cf-comment-btn"
            type="button"
            data-testid="comment-btn"
            aria-controls="cf-feedback-panel"
            aria-expanded={railVisible}
            aria-pressed={commentMode}
            title={commentMode ? (!panelOpen || (sheetLayout() && !sheetExpanded) ? "Show draft notes" : "Done commenting (C or Esc)") : "Comment mode (C)"}
            onClick={() => {
              if (commentMode && !panelOpen) { setPanelOpen(true); setSheetExpanded(notes.length > 0 || composerOpen || readOnly); }
              else if (commentMode && sheetLayout() && !sheetExpanded) setSheetExpanded(true);
              else armComment(!commentMode);
            }}
          >
            <span class="cf-dot" aria-hidden="true">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d={BUBBLE_PATH} />
              </svg>
            </span>
            <span>Comment</span>
            <span class={`cf-count${notes.length > 0 ? " on" : ""}`} aria-label={`${notes.length} draft notes`}>
              {notes.length}
            </span>
          </button>
          <button
            type="button"
            class="cf-end-btn"
            data-testid="end-review"
            title="Send any draft notes, end this review and close the window"
            disabled={locked || sessionClosed}
            onClick={() => { void endReview(); }}
          >
            End review
          </button>
          {settingsOpen ? (
            <div id="cf-settings-panel" class="cf-settings-panel open" data-testid="settings-panel" role="dialog" aria-label="Display" onKeyDown={(event) => {
              if (!(event.target instanceof HTMLButtonElement)) return;
              const group = event.target.closest(".pills");
              if (!group) return;
              const buttons = Array.from(group.querySelectorAll("button"));
              const index = buttons.indexOf(event.target);
              const next = event.key === "ArrowRight" || event.key === "ArrowDown" ? index + 1
                : event.key === "ArrowLeft" || event.key === "ArrowUp" ? index - 1
                : event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : null;
              if (next === null) return;
              event.preventDefault();
              const button = buttons[(next + buttons.length) % buttons.length];
              button?.focus(); button?.click();
            }}>
              <div class="preview" aria-hidden="true">
                <span class="swatch swatch-canvas" /><span class="swatch swatch-surface" /><span class="swatch swatch-accent" />
                <span class="body">Body Aa</span>
                <span class="mono">Mono 012</span>
              </div>
              <div>
                <div class="lbl">
                  Font<span class="d">Body and headings</span>
                </div>
                <div class="pills" data-testid="typeface-pills">
                  {typefacePills.map((face) => (
                    <button
                      type="button"
                      data-typeface={face}
                      data-testid={`typeface-${face}`}
                      aria-pressed={appearance.typeface === face}
                      onClick={() => setAppearance((c) => ({ ...c, typeface: face }))}
                    >
                      {typefaceLabels[face]}
                    </button>
                  ))}
                </div>
              </div>
              <div>
                <div class="lbl">
                  Size<span class="d">Text and controls</span>
                </div>
                <div class="pills" data-testid="scale-pills">
                  {scalePills.map((scale) => (
                    <button
                      type="button"
                      data-scale={scale}
                      aria-pressed={appearance.scale === scale}
                      onClick={() => setAppearance((c) => ({ ...c, scale }))}
                    >
                      {scaleLabels[scale]}
                    </button>
                  ))}
                </div>
              </div>
              <div>
                <div class="lbl">
                  Theme<span class="d">Surfaces</span>
                </div>
                <div class="pills" data-testid="skin-pills">
                  {skinPills.map((t) => (
                    <button
                      type="button"
                      data-skin={t}
                      aria-pressed={appearance.theme === t}
                      onClick={() => setAppearance((c) => ({ ...c, theme: t, accent: (settings.themes[t] as readonly string[]).includes(c.accent) ? c.accent : settings.defaultAccent }))}
                    >
                      <span class="sw" aria-hidden="true">
                        <i class="sw-canvas" />
                        <i class="sw-accent" />
                      </span>
                      {themeLabels[t]}
                    </button>
                  ))}
                </div>
              </div>
              <div>
                <div class="lbl">
                  Mode<span class="d">Light, dark or the system</span>
                </div>
                <div class="pills">
                  {(Object.keys(modeLabels) as AppearanceMode[]).map((m) => (
                    <button
                      type="button"
                      aria-pressed={appearance.mode === m}
                      onClick={() => setAppearance((c) => ({ ...c, mode: m }))}
                    >
                      {modeLabels[m]}
                    </button>
                  ))}
                </div>
              </div>
              <div>
                <div class="lbl">Accent<span class="d">Curated for this theme</span></div>
                <div class="pills" data-testid="accent-pills">
                  {settings.themes[appearance.theme].map((accent) => (
                    <button type="button" data-accent={accent}
                      aria-pressed={appearance.accent === accent}
                      onClick={() => setAppearance((current) => ({ ...current, accent }))}>
                      {accent === "green" ? "Deep green" : accent === "plum" ? "Plum" : "Violet"}
                    </button>
                  ))}
                </div>
              </div>
              <p class="hint">Applies to this review surface and is remembered in this browser.</p>
            </div>
          ) : null}
        </div>
      </header>

      {commentMode ? (
        <div ref={hintRef} class="cf-hint on" data-testid="comment-hint" data-capture-mode={hintMode}>
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v8a1.5 1.5 0 0 1-1.5 1.5h-7l-4.5 3.5v-3.5H5A1.5 1.5 0 0 1 3.5 15V7A1.5 1.5 0 0 1 5 5.5Z" /></svg>
          <span role="status"><strong>{captureMode === "region" ? "Select area is on." : captureMode === "element" ? "Pick part is on." : "Comment mode."}</strong> {captureMode === "region" ? "Drag a box on the document." : commentInstruction()}</span>
          {captureMode ? <button type="button" class="cf-hint-leave" data-testid="capture-cancel" onClick={() => { setCaptureMode(null); captureModeRef.current = null; }}>Cancel capture</button> : null}
          <button type="button" class="cf-hint-leave" data-testid="comment-leave" onClick={() => armComment(false)}>
            Done commenting
          </button>
        </div>
      ) : null}

      <nav class="cf-section-route" aria-label="Document sections" data-rail={railVisible ? "open" : "closed"}>
        <span class="cf-kicker">Sections</span>
        <ol>
          {sections.map((section) => (
            <li data-level={section.level} data-active={section.id === activeSection ? "true" : "false"}>
              <a href={`#${section.id}`} aria-current={section.id === activeSection ? "location" : undefined}>
                {section.label}
              </a>
            </li>
          ))}
        </ol>
      </nav>

      {/* Quiet float — Comment capture chip */}
      {pendingPin && !composerOpen ? (
        <div
          class="cf-float on"
          data-testid="float-chip"
          ref={floatRef}
          style={`left:${Math.max(runtime.lengths.px8, pendingPin.clientX - runtime.lengths.px40)}px;top:${Math.min(Math.max(runtime.lengths.px8, pendingPin.clientY + runtime.lengths.px8), window.innerHeight - runtime.lengths.px48)}px`}
        >
          <button type="button" class="main" data-testid="float-comment" onClick={openComposerFromFloat}>
            <span class="ico" aria-hidden="true">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path d={BUBBLE_PATH} />
              </svg>
            </span>
            <span class="lab">{kindLabels[targetKindOf(pendingPin.captured)]}</span>
            <span class="q">{captureQuote(pendingPin.captured)}</span>
            <span class="cf-float-action">Write note</span>
          </button>
          <button
            type="button"
            class="esc"
            data-testid="float-esc"
            onClick={closeComposer}
          >
            Cancel
          </button>
        </div>
      ) : null}

      {/* Composer — note body */}
      {composerOpen ? (
        <div
          class="cf-composer on"
          data-testid="composer"
          ref={composerRef}
          style={composerPositionStyle(
            pendingPin?.clientX ?? editAtRef.current?.x ?? 40,
            pendingPin?.clientY ?? editAtRef.current?.y ?? 80,
          )}
        >
          <div class="title">{editingId ? "Edit note" : "New note"}</div>
          <div class="q">
            {(() => {
              const editing = editingId ? notes.find((n) => n.client_id === editingId) : null;
              if (editing) return targetKindOf(editing) === "document" ? "Whole document" : `${kindLabels[targetKindOf(editing)]} · ${noteQuote(editing)}`;
              if (pendingPin) return targetKindOf(pendingPin.captured) === "document" ? "Whole document" : `${kindLabels[targetKindOf(pendingPin.captured)]} · ${captureQuote(pendingPin.captured)}`;
              return "";
            })()}
          </div>
          <textarea
            ref={composerTextRef}
            data-testid="composer-text"
            aria-label="Note"
            placeholder="Write your note"
            maxLength={config.review_limits.max_text_utf16}
            readOnly={locked}
            value={composerBody}
            onInput={(e) => setComposerBody(e.currentTarget.value)}
          />
          {discardPrompt ? <div class="cf-discard" role="alert" data-testid="discard-prompt">
            <p>{discardPrompt}</p>
            <button type="button" onClick={() => { setDiscardPrompt(null); composerTextRef.current?.focus(); }}>Keep writing</button>
            <button type="button" data-testid="discard-note" disabled={locked} onClick={closeComposer}>Discard note</button>
          </div> : null}
          <div class="row">
            <button type="button" class="pri" data-testid="composer-save" disabled={locked || !composerBody.trim()} onClick={saveComposer}>
              Save note
            </button>
            {editingId ? (
              <button
                type="button"
                class="danger"
                data-testid="composer-delete"
                disabled={locked}
                onClick={() => removeNote(editingId)}
              >
                Remove note
              </button>
            ) : null}
            <button type="button" data-testid="composer-cancel" disabled={locked} onClick={requestCancelComposer}>
              Cancel
            </button>
          </div>
        </div>
      ) : null}

      {/* Notes rail — dock grammar (Comment mode only) */}
      <aside
        id="cf-feedback-panel"
        class="cf-dock"
        data-open={railVisible ? "true" : "false"}
        data-expanded={sheetExpanded ? "true" : "false"}
        data-sent={sentReview ? "true" : "false"}
        data-testid="notes-dock"
        aria-label="Review notes"
        aria-labelledby="cf-feedback-title"
        hidden={!railVisible}
        ref={dockRef}
      >
        <div class="hd" onPointerDown={(event) => { dockRef.current?.setAttribute("data-drag-start", String(event.clientY)); }} onPointerUp={(event) => {
          const start = Number(dockRef.current?.getAttribute("data-drag-start"));
          if (Number.isFinite(start) && start - event.clientY >= 20) setSheetExpanded(true);
          dockRef.current?.removeAttribute("data-drag-start");
        }}>
          <b id="cf-feedback-title">Draft notes</b>
          <span id="dockCount" class="cf-count" aria-label={`${notes.length} draft notes`}>
            {notes.length}
          </span>
          <button type="button" class="cf-notes-expand" data-testid="notes-expand"
            aria-expanded={sheetExpanded} aria-controls="cf-queued-notes"
            onClick={() => setSheetExpanded((expanded) => !expanded)}>
            {sheetExpanded ? "Back to document" : "Show notes"}
          </button>

        </div>

      {/* One scroll area holds the drafts and Earlier feedback at their
          natural height; the capture buttons and the verdict stay fixed. */}
      <div class="cf-dock-body" data-testid="notes-body" ref={bodyRef}>
      {restoreNotice ? <div class="cf-restore" role="status" data-testid="restore-notice"><span>{restoreNotice}</span>
        <button type="button" onClick={() => setRestoreNotice(null)}>Dismiss</button></div> : null}
      {verdictNotice && railVisible && !(sheetLayout() && !sheetExpanded) ? clearedNotice("cf-review-sent in-rail") : null}
      {sentReview && railVisible && !(sheetLayout() && !sheetExpanded) ? (
        <div class="cf-review-sent in-rail" role="status" data-testid="review-sent">
          <span>{sentReview} It is listed under Earlier feedback below.</span>
          {dismissSent}
        </div>
      ) : null}


        <div id="cf-queued-notes" class="list" data-testid="notes-list">
          {!notes.length ? (
            <div class="empty" data-testid="notes-empty">
              <span class="t">No draft notes</span>
              <span class="h">{commentInstruction()}</span>
            </div>
          ) : (
            notes.map((note, index) => (
              <article
                key={note.client_id}
                class="cf-note-row"
                data-testid="note-row"
                data-id={note.client_id}
                tabindex={0}
                onClick={(e) => openNoteEditor(note, { x: e.clientX, y: e.clientY })}
                onKeyDown={(e) => {
                  if (e.target !== e.currentTarget) return;
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    const rect = e.currentTarget.getBoundingClientRect();
                    openNoteEditor(note, { x: rect.left, y: rect.bottom });
                  }
                }}
              >
                <span class="glyph" aria-hidden="true">
                  <svg viewBox="0 0 24 24">
                    <path fill="currentColor" d={SPEECH_PATH} />
                  </svg>
                </span>
                <div>
                  <div class="k">
                    {kindLabels[targetKindOf(note)]} · #{index + 1}
                    <button type="button" class="cf-text-action" data-testid="note-edit"
                      disabled={locked} aria-label={`Edit note ${index + 1}`}
                      onClick={(e) => { e.stopPropagation(); openNoteEditor(note, { x: e.clientX, y: e.clientY }); }}>
                      Edit
                    </button>
                    <button
                      type="button"
                      class="cf-text-action"
                      data-testid="note-remove"
                      disabled={locked}
                      aria-label={`Remove note ${index + 1}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        removeNote(note.client_id);
                      }}
                    >
                      Remove
                    </button>
                  </div>
                  <div class="a">{targetKindOf(note) === "document" ? "Whole document" : (note.target_summary ?? note.block_label).replace(/^(Text|Element|Area):\s*/u, "")}</div>
                  <div class="b">{note.body || "…"}</div>
                </div>
              </article>
            ))
          )}
        </div>

        <ThreadRail config={config} documentRoot={documentRoot} expanded={historyOpen} onToggle={setHistoryOpen} busy={busy} hold={hold}
          onWithdrawn={(target) => {
            // The agent no longer sees that note: a draft that still holds it is a new review.
            setAttempt((current) => (current?.eventId === target ? null : current));
            setStatus("Note withdrawn. The agent is told it was withdrawn.");
          }} />
      </div>
      {/* Undo sits outside the scroll area, so it is in view wherever the
          removed note was in the list. */}
      {/* Each removed draft note can come back until the review is sent,
          also after a reload (A8): Undo brings back the newest each time. */}
      {/* Another window writes this review (one writer): this window's
          words stay to read and copy; Edit here loads the saved draft. */}
      {/* What this window had not saved when Edit here loaded the saved
          draft (2): it stays, also over a reload, until it is closed. */}
      {notSavedBlock ? <div class="cf-undo cf-not-saved" role="region" aria-labelledby="cf-not-saved-title" data-testid="not-saved-here">
        <strong id="cf-not-saved-title">Not saved from this window</strong>
        {endBlocked ? <p role="alert" data-testid="end-blocked">{END_BLOCKED_TEXT} Copy it, or end without it.</p> : null}
        <pre class="cf-not-saved__text" tabIndex={0}>{notSavedBlock}</pre>
        <button type="button" data-testid="not-saved-copy" onClick={() => {
          void navigator.clipboard.writeText(notSavedBlock).then(
            () => setStatus("Copied."),
            () => setStatus("Copying did not work. Select the text and copy it."),
          );
        }}>Copy</button>
        <button type="button" data-testid="not-saved-close" disabled={locked} onClick={() => { setNotSaved(""); setNotSavedForms(""); setEndBlocked(false); }}>Close</button>
        {endBlocked ? <button type="button" data-testid="end-without-text" disabled={locked} onClick={() => { void endReview(true); }}>End without this text</button> : null}
      </div> : null}
      {readOnly ? <div class="cf-undo cf-other-window" data-testid="other-window">
        {staleCopy ? STALE_COPY_TEXT : OTHER_WINDOW_TEXT}
        <button type="button" data-testid="edit-here" disabled={busy} onClick={() => void editHere()}>Edit here</button>
      </div> : null}
      {removed.length ? <div class="cf-undo" role="status" data-testid="undo-bar">
        {removed.length === 1 ? "Note removed." : `${removed.length} notes removed.`}
        <button type="button" data-testid="undo-remove" disabled={locked}
          aria-label={removed.length === 1 ? "Undo: bring back the removed note" : "Undo: bring back the last removed note"} onClick={() => {
          const last = removed[removed.length - 1]!;
          setNotes(current => {
            if (current.some((note) => note.client_id === last.note.client_id)) return current;
            const restored = [...current];
            restored.splice(Math.min(last.index, restored.length), 0, last.note);
            return restored;
          });
          setRemoved((current) => current.slice(0, -1));
          setStatus("Note restored.");
        }}>Undo</button>
      </div> : null}
      {moreBelow ? <div class="cf-more-below" data-testid="more-below" aria-hidden="true">More below ↓</div> : null}

        {/* Advanced tools — secondary path for a11y + qualification bridges */}
        <div class="cf-capture-options">
          {/* A tool press takes over from the selection, so a pending selection
              pin must not land between the press and its click; under load
              that lost the click (TSK-159). */}
          <div
            class="cf-capture-tools"
            aria-label="Choose feedback target"
            onPointerDown={() => clearTimeout(selectionPinTimerRef.current)}
          >
            <button
              class="cf-secondary-action"
              type="button"
              data-testid="tool-select-area"
              disabled={locked}
              aria-pressed={captureMode === "region"}
              onClick={() => {
                setHintMode("region");
                const next = captureMode === "region" ? null : "region";
                setCaptureMode(next);
                captureModeRef.current = next;
                if (next) setSheetExpanded(false);
              }}
            >
              Select area
            </button>
            <button
              class="cf-secondary-action"
              type="button"
              data-testid="tool-whole-doc"
              disabled={locked}
              onClick={(event) => {
                const captured = captureDocument(documentRoot);
                const rect = event.currentTarget.getBoundingClientRect();
                if (captured) pinCapture(captured, rect.left, rect.top, { openComposer: true, targetRect: rect });
                else setStatus("The document is not ready for whole-document feedback.");
              }}
            >
              Whole document
            </button>
          </div>
          <details class="cf-tools"><summary>Capture with the keyboard</summary>
            <p class="cf-tools-help">Select text with the keyboard, then Add selected text. Or press Pick part, Tab to a part and press Enter.</p>
            <div class="cf-capture-tools">            <button
              class="cf-secondary-action"
              type="button"
              data-testid="tool-add-text"
              disabled={locked}
              onPointerDown={stashSelection}
              onClick={addNoteFromSelection}
            >
              Add selected text
            </button>
            <button
              class="cf-secondary-action"
              type="button"
              data-testid="tool-pick-element"
              disabled={locked}
              aria-pressed={captureMode === "element"}
              onClick={() => {
                setHintMode("element");
                const next = captureMode === "element" ? null : "element";
                setCaptureMode(next);
                captureModeRef.current = next;
              }}
            >
              Pick part
            </button>
</div></details>
        </div>

        <div class="ft">
          <div class="path" role="status" data-testid="draft-save-state" data-state={saveState}>
            {loadFailed && !serviceReady ? "Pictures and form answers are not saved yet."
              : saveState === "failed" ? "Your draft is not saved yet."
              : saveState === "too_large" ? "Your draft is too large to save."
              : "Draft notes are sent only when you submit this review."}
          </div>
          <label class="cf-verdict">
            <span>Verdict</span>
            <select
              id="cf-review-verdict"
              disabled={locked}
              value={verdict}
              aria-invalid={verdictError ? "true" : undefined}
              aria-describedby={verdictError ? "cf-verdict-error" : undefined}
              onChange={(e) => { setVerdict(e.currentTarget.value as ReviewVerdict); setVerdictCleared(false); setVerdictNotice(false); dropAgain(); setVerdictError(null); setInstructionError(null); }}
            >
              <option value="">Choose a verdict</option>
              <option value="approve">Approve</option>
              <option value="approve_with_notes">Approve with notes</option>
              <option value="request_changes">Request changes</option>
            </select>
            {verdictError ? <span class="cf-field-error" id="cf-verdict-error" data-testid="verdict-error">{verdictError}</span> : null}
          </label>
          <label class="cf-verdict">
            <span>{verdict === "request_changes" ? "Required change" : "Review summary (optional)"}</span>
            {verdict === "request_changes" ? <span class="cf-field-hint" data-testid="instruction-hint">Needed for Request changes.</span> : null}
            <textarea
              id="cf-review-instruction"
              aria-invalid={instructionError ? "true" : undefined}
              aria-describedby={instructionError ? "cf-instruction-error" : undefined}
              rows={2}
              maxLength={config.review_limits.max_text_utf16}
              disabled={busy}
              readOnly={readOnly}
              value={instruction}
              onInput={(e) => { setInstruction(e.currentTarget.value); setInstructionError(null); }}
            />
            {instructionError ? <span class="cf-field-error" id="cf-instruction-error" data-testid="instruction-error">{instructionError}</span> : null}
          </label>
          <button
            type="button"
            class={`pri${notes.length === 0 ? " is-empty" : ""}`}
            id="submitAllBtn"
            data-testid="submit-all"
            disabled={locked || (notes.length === 0 && verdict === "approve_with_notes")}
            onClick={() => void submitFromButton()}
          >
            {notes.length === 0 ? "Submit review" : `Submit review (${notes.length})`}
          </button>
          <p class="cf-status" role="status" aria-live="polite">
            {status}
          </p>
          {eventMessage ? <p class="cf-event-message">{eventMessage}</p> : null}
        </div>
      </aside>

      {sentReview && (!railVisible || (sheetLayout() && !sheetExpanded)) ? (
        <div class="cf-review-sent" role="status" data-testid="review-sent">
          <span>{sentReview} Turn on Comment to see it under Earlier feedback.</span>
          {dismissSent}
        </div>
      ) : null}

      {/* With the notes closed it floats below the top bar, away from a
          message at the foot of the window; open, the panel holds it. */}
      {verdictNotice && !(railVisible && !(sheetLayout() && !sheetExpanded)) ? clearedNotice("cf-review-sent") : null}

      {toast ? (
        <div class="cf-toast on" role="status" data-testid="toast">
          {toast}
        </div>
      ) : null}
    </div>
  );
}

function regionDraftStyle(draft: RegionDraft): string {
  const left = Math.min(draft.start.x, draft.current.x);
  const top = Math.min(draft.start.y, draft.current.y);
  return `left:${left}px;top:${top}px;width:${Math.abs(draft.current.x - draft.start.x)}px;height:${Math.abs(draft.current.y - draft.start.y)}px`;
}

/** The width at which the notes rail becomes a bottom sheet (styles.css). */
function sheetLayout(): boolean {
  return window.matchMedia(runtime.compactQuery).matches;
}

function composerPositionStyle(clientX: number, clientY: number): string {
  const width = Math.min(runtime.lengths.px360, Math.max(runtime.lengths.px240, window.innerWidth - runtime.lengths.px24));
  const left = Math.min(Math.max(runtime.lengths.px12, clientX - runtime.lengths.px20), Math.max(runtime.lengths.px12, window.innerWidth - width - runtime.lengths.px12));
  const top = Math.min(Math.max(runtime.lengths.px12, clientY + runtime.lengths.px16), Math.max(runtime.lengths.px12, window.innerHeight - runtime.lengths.px280));
  return `left:${left}px;top:${top}px;width:${width}px`;
}

/** The size of a value as a request body. */
function jsonBytes(value: unknown): number {
  return new TextEncoder().encode(JSON.stringify(value)).byteLength;
}

/** Why a request failed, in the service's words where it gave any, and whether the session is closed. */
function refusalOf(error: unknown): { readonly closed: boolean; readonly reason: string } {
  const refusal = error instanceof PresentRequestError ? parseServiceError(error.message) : null;
  return { closed: refusal?.error === "session_closed", reason: refusal?.message ?? (error instanceof Error ? error.message : String(error)) };
}

/** A refusal for a review over the request limit, in kilobytes. */
function tooLarge(bytes: number, limit: number): string {
  return `This review is too large to send: ${Math.ceil(bytes / 1024)} KB of at most ${Math.floor(limit / 1024)} KB. Shorten or remove notes, then send it.`;
}

function noteQuote(note: PendingFeedback): string {
  return (note.target_summary ?? note.block_label).replace(/^(Text|Element|Area):\s*/, "").slice(0, 96);
}

/**
 * Where a marker sits: its box in document coordinates, the side of its
 * anchor it takes (the gutter to the left, the right of a narrow anchor, or
 * above its line where there is no room beside it), and how far it may move
 * away from its line and still read as that line's marker.
 */
interface MarkerSpot {
  left: number;
  top: number;
  width: number;
  side: "gutter" | "right" | "above";
  reach: number;
  /** For a marker above its line, the top it takes below the line on overflow. */
  below: number;
}

/** The width of a marker whose number has as many digits as `index + 1`. */
function markerWidth(index: number): number {
  return runtime.lengths.px46 + runtime.lengths.px8 * (String(index + 1).length - 1);
}

/** The height of one line of a text note's block, for how far its marker may move down. */
function lineHeightOf(documentRoot: HTMLElement, blockId: string): number {
  const block = documentRoot.querySelector<HTMLElement>(`[data-cf-block-id="${CSS.escape(blockId)}"]`);
  if (!block) return 0;
  const style = getComputedStyle(block);
  const line = parseFloat(style.lineHeight);
  return Number.isFinite(line) ? line : 1.2 * (parseFloat(style.fontSize) || 16);
}

/**
 * The leftmost place a marker may start, in document coordinates: 2 px from
 * the window's edge, or past the sections list while it shows (it is fixed,
 * so a marker over it would hide an entry that no scroll can uncover).
 */
function markerFloor(root: DOMRect): number {
  const route = document.querySelector<HTMLElement>(".cf-section-route")?.getBoundingClientRect();
  return route && route.width > 0 ? route.right + runtime.lengths.px2 - root.left : runtime.lengths.px2 - root.left;
}

/**
 * Pass10 marker placement in document coordinates: every marker parks in the
 * gutter immediately left of the line it points at (a text note's selected
 * line, else the top of its element or area). With no gutter, as for a full
 * width block on a phone, it sits right of a narrow anchor, else above the
 * line at the anchor's right end: never on the words or area it marks.
 */
function markerPlacement(
  documentRoot: HTMLElement,
  note: PendingFeedback,
  meta: { ay: number } | undefined,
  index: number,
  markerEpoch: number,
): MarkerSpot | null {
  const anchor = targetRect(documentRoot, note, markerEpoch);
  if (!anchor) return null;
  const root = documentRoot.getBoundingClientRect();
  if (root.width <= 0) return null;
  const text = targetKindOf(note) === "text";
  // A prose note's marker keeps to its block's edges, level with the first
  // selected line; a figure-word note's marker sits beside the label itself.
  const block = documentRoot.querySelector<HTMLElement>(`[data-cf-block-id="${CSS.escape(note.block_id)}"]`);
  const prose = text && block && !block.querySelector("[data-cf-review-text-base]");
  const words = text && resolveTextRanges(documentRoot, note.block_id, note.selector!).length > 0;
  const blockRect = prose ? block.getBoundingClientRect() : null;
  const rect = blockRect && words ? new DOMRect(blockRect.left, anchor.top, blockRect.width, anchor.height) : anchor;
  const left = rect.left - root.left;
  const top = rect.top - root.top;
  const width = markerWidth(index);
  const floor = markerFloor(root);
  const clamp = (x: number): number => Math.max(floor, Math.min(x, innerWidth - root.left - width * 1.03 - runtime.lengths.px8));
  const line = text && !words ? top + (meta?.ay ?? 0) * rect.height : top;
  // A marker beside its line may move down while it still covers runtime.lengths.px10 px of
  // the line: of the selected line for a text note, else of its anchor.
  const extent = text ? lineHeightOf(documentRoot, note.block_id) : rect.height;
  const reach = Math.max(0, extent - runtime.lengths.px10);
  // A gutter narrowed by the sections list keeps the marker past the list,
  // closer to its line, up to touching it but never over it.
  const gutter = Math.max(left - width - runtime.lengths.px8, floor);
  if (gutter >= runtime.lengths.px2 && gutter + width <= left) return { left: clamp(gutter), top: Math.max(runtime.lengths.px2, line - runtime.lengths.px2), width, side: "gutter", reach, below: 0 };
  const right = left + rect.width + runtime.lengths.px8;
  if (right + width <= root.width - runtime.lengths.px2) return { left: clamp(right), top: Math.max(runtime.lengths.px2, line - runtime.lengths.px2), width, side: "right", reach, below: 0 };
  const end = Math.min(left + rect.width, root.width - runtime.lengths.px2) - width;
  const above = Math.max(runtime.lengths.px2, line - markerHeight() - runtime.lengths.px4);
  return { left: clamp(Math.max(runtime.lengths.px2, end)), top: above, width, side: "above", reach: runtime.lengths.px4, below: line + extent + runtime.lengths.px4 };
}

/**
 * Every note's marker, placed so that no two overlap (TSK-158) and each
 * stays by its own line. Markers are placed top to bottom. One whose place is
 * taken first moves along its line, down for a marker beside its anchor and
 * up for one above it, within its reach. Where that is not enough it tries
 * the places just past each marker already placed, nearest first, further
 * from its anchor (left, or right of a narrow anchor), while it stays on
 * screen and clear of the sections list. Only when none is free does it
 * overflow down its own place to the first free one: down the gutter
 * beside its line, or, for a marker above its line, from just below the line.
 * Overflow never rises, so it never reaches under the page's fixed comment
 * hint at the top.
 */
function markerPlacements(
  documentRoot: HTMLElement,
  notes: readonly PendingFeedback[],
  meta: Map<string, { ay: number }>,
  markerEpoch: number,
): (MarkerSpot | null)[] {
  const spots = notes.map((note, index) => markerPlacement(documentRoot, note, meta.get(note.client_id), index, markerEpoch));
  const height = markerHeight();
  const gap = runtime.lengths.px2;
  const root = documentRoot.getBoundingClientRect();
  const floor = markerFloor(root);
  const ceiling = innerWidth - root.left - runtime.lengths.px8;
  const placed: MarkerSpot[] = [];
  const hit = (box: MarkerSpot): MarkerSpot | undefined =>
    placed.find((other) => box.left < other.left + other.width + gap && other.left < box.left + box.width + gap && box.top < other.top + height + gap && other.top < box.top + height + gap);
  // The free place nearest `spot` at `left`, moving up or down past each
  // marker in the way, within `reach` of the line; else none.
  const settle = (spot: MarkerSpot, left: number, reach: number, up: boolean): MarkerSpot | null => {
    const box = { ...spot, left };
    for (let other = hit(box); other; other = hit(box)) {
      box.top = up ? other.top - height - gap : other.top + height + gap;
      if (Math.abs(box.top - spot.top) > reach || box.top < runtime.lengths.px2) return null;
    }
    return box;
  };
  const order = spots
    .map((spot, index) => ({ spot, index }))
    .filter((item): item is { spot: MarkerSpot; index: number } => item.spot !== null)
    .sort((a, b) => a.spot.top - b.spot.top || a.index - b.index);
  for (const { spot, index } of order) {
    const up = spot.side === "above";
    // Its own place, then the place just outside each placed marker, nearest
    // first: a free gap anywhere in the row is found, not only on a grid.
    const out = spot.side === "right" ? 1 : -1;
    const lefts = [spot.left, ...placed.map((other) => (out === 1 ? other.left + other.width + gap : other.left - spot.width - gap))]
      .filter((left, i) => i === 0 || ((left - spot.left) * out > 0 && left >= floor && left + spot.width <= ceiling))
      .sort((a, b) => Math.abs(a - spot.left) - Math.abs(b - spot.left));
    let chosen: MarkerSpot | null = null;
    for (const left of lefts) {
      chosen = settle(spot, left, spot.reach, up);
      if (chosen) break;
    }
    // Moving down past every marker in the way always ends at a free place.
    chosen ??= settle(up ? { ...spot, top: spot.below } : spot, spot.left, Infinity, false) ?? spot;
    spots[index] = chosen;
    placed.push(chosen);
  }
  return spots;
}

/** A marker's height: 26 px, raised by the button minimum of 2.25rem (styles.css). */
function markerHeight(): number {
  return Math.max(runtime.lengths.px26, runtime.minimumMarkerRem * (parseFloat(getComputedStyle(document.documentElement).fontSize) || runtime.lengths.px16));
}

/** The faint outline of a saved area, in document coordinates; none for a whole-document note. */
function savedRegionStyle(documentRoot: HTMLElement, note: PendingFeedback, markerEpoch: number): string | null {
  const selector = note.region_selector;
  if (!selector || targetKindOf(note) === "document") return null;
  const rect = targetRect(documentRoot, note, markerEpoch);
  if (!rect || rect.width <= 0 || rect.height <= 0) return null;
  const root = documentRoot.getBoundingClientRect();
  return `left:${rect.left - root.left}px;top:${rect.top - root.top}px;width:${rect.width}px;height:${rect.height}px`;
}

function targetRect(documentRoot: HTMLElement, note: PendingFeedback, _markerEpoch: number): DOMRect | null {
  if (note.region_selector) return resolveRegion(documentRoot, note.region_selector);
  if (note.entity_selector) {
    const entity = resolveEntity(documentRoot, note.block_id, note.entity_selector.entity_id);
    if (entity) return entity.getBoundingClientRect();
  }
  if (note.element_selector) {
    return resolveElement(documentRoot, note.block_id, note.element_selector)?.getBoundingClientRect() ?? null;
  }
  if (note.selector) {
    const block = documentRoot.querySelector<HTMLElement>(`[data-cf-block-id="${CSS.escape(note.block_id)}"]`);
    return resolveTextRanges(documentRoot, note.block_id, note.selector)[0]?.getBoundingClientRect() ?? block?.getBoundingClientRect() ?? null;
  }
  return (
    documentRoot.querySelector<HTMLElement>(`[data-cf-block-id="${CSS.escape(note.block_id)}"]`)?.getBoundingClientRect() ?? null
  );
}

// The state of an earlier note in words, never its enum value (the detail
// line below it, `anchorNotice`, says why): "moved" only when the anchor
// reports a change.
function visiblePart(rect: DOMRect): DOMRect | null {
  const top = Math.max(rect.top, 0);
  const bottom = Math.min(rect.bottom, window.innerHeight);
  const left = Math.max(rect.left, 0);
  const right = Math.min(rect.right, window.innerWidth);
  return bottom - top >= 4 && right - left >= 4 ? new DOMRect(left, top, right - left, bottom - top) : null;
}

/** The review draft as the page stores it, for the page's entry point. */
export type ReviewDraft = Draft;

interface Draft {
  /** A draft without one counts as older. */
  readonly revision?: number;
  readonly notes: readonly PendingFeedback[];
  readonly verdict: ReviewVerdict | "";
  readonly instruction: string;
  /** The open editor, while it holds words no note has. */
  readonly editor?: { readonly body: string; readonly editingId: string | null; readonly pin: PendingPin | null } | null;
  /** The number of a review that was sent and not confirmed, and the revision and words it stands for. */
  readonly attempt?: { readonly fingerprint: string; readonly eventId: string } | null;
  /** In this tab's copy only: the service version these words are newer than. */
  readonly unsavedSince?: number;
  /** Form answers entered and not sent, by form and question (A3). */
  readonly forms?: Readonly<Record<string, FormDraft>>;
  /** Draft notes removed since the last review was sent, newest last (A8). */
  readonly removed?: readonly RemovedNote[];
  /** What a window had not saved when Edit here loaded the saved draft (2). */
  readonly notSaved?: string;
  /** The form answers of that block, apart from the words: the tab's copy never holds them. */
  readonly notSavedForms?: string;
  /** A verdict for an earlier revision was cleared and none chosen since; never the old verdict. */
  readonly verdictCleared?: boolean;
}

/** A removed draft note and the place it had in the list. */
interface RemovedNote {
  readonly note: PendingFeedback;
  readonly index: number;
}

/** What makes two sends the same review: the revision, the verdict and the words, without pictures. */
function reviewFingerprint(revision: number, verdict: ReviewVerdict, instruction: string, notes: readonly PendingFeedback[]): string {
  const normalized = notes.map(({ target_summary: _s, ...note }) => ({ ...note, body: note.body.trim() }));
  return JSON.stringify([revision, verdict, instruction.trim(), normalized.map(withoutPicture)]);
}

/** Whether there is anything a reload must bring back. */
function hasDraft({ notes, verdict, instruction, editor, forms, removed, notSaved, notSavedForms, verdictCleared }: Draft): boolean {
  return Boolean(notes.length || verdict || instruction.trim() || editor
    || Object.keys(forms ?? {}).length || removed?.length || notSaved || notSavedForms || verdictCleared);
}

/** Whether `kept` is this very note with the same words and place, and with its picture if it has one. */
function holdsNote(kept: PendingFeedback | undefined, note: PendingFeedback): boolean {
  return JSON.stringify(kept && !note.excerpt?.image ? withoutPicture(kept) : kept) === JSON.stringify(note);
}

/** The notes of a draft and those that stand in Undo. */
function everyNote(draft: Draft | null): readonly PendingFeedback[] {
  return draft ? [...draft.notes, ...(draft.removed ?? []).map(({ note }) => note)] : [];
}

/**
 * What stays of a window's draft once the review `sent` is known to be
 * stored: every part that no longer equals what was sent, and a sent note
 * whose changed text is still in the open editor.
 */
export function withoutSent(shown: Draft, sent: Draft): Draft {
  const stays = (note: PendingFeedback): boolean => !everyNote(sent).some((kept) => holdsNote(kept, note));
  return {
    ...shown,
    notes: shown.notes.filter((note) => note.client_id === shown.editor?.editingId || stays(note)),
    instruction: shown.instruction === sent.instruction ? "" : shown.instruction,
    verdict: shown.verdict === sent.verdict ? "" : shown.verdict,
    attempt: shown.attempt?.eventId === sent.attempt?.eventId ? null : shown.attempt!,
    removed: (shown.removed ?? []).filter(({ note }) => stays(note)),
  };
}

/** The parts that hold something, each once, on lines of their own. */
function joined(parts: readonly (string | undefined)[]): string {
  return [...new Set(parts)].filter(Boolean).join("\n");
}

/**
 * The block "Not saved from this window" after Edit here: what the saved
 * draft's block and this window's block hold, then what this window shows
 * and the saved draft does not. `words` has it as plain lines to read and
 * copy: notes, removed notes still in Undo, the note being written and the
 * summary. `answers` has the form answers. `notes` has each of those notes
 * whole, matched by its own identity and never by its text alone.
 */
export function notInSaved(shown: Draft, saved: Draft | null): { readonly words: string; readonly answers: string; readonly notes: readonly RemovedNote[] } {
  const lines = [saved?.notSaved, shown.notSaved];
  const answers = [saved?.notSavedForms, shown.notSavedForms];
  const notes: RemovedNote[] = [];
  const kept = everyNote(saved);
  const keep = (label: string, note: PendingFeedback, index: number): void => {
    if (kept.some((item) => holdsNote(item, note))) return;
    lines.push(`${label}: ${note.body}`);
    // Beside another version of the same note it needs a number of its own.
    notes.push({ note: kept.some((item) => item.client_id === note.client_id) ? { ...note, client_id: crypto.randomUUID() } : note, index });
  };
  shown.removed?.forEach(({ note, index }) => keep("Removed note", note, index));
  shown.notes.forEach((note, index) => keep("Note", note, index));
  const typing = shown.editor?.body.trim();
  if (typing && typing !== (saved?.editor?.body ?? "").trim()) lines.push(`Note being written: ${typing}`);
  const summary = shown.instruction.trim();
  if (summary && summary !== (saved?.instruction ?? "").trim()) lines.push(`Summary: ${summary}`);
  for (const [key, form] of Object.entries(shown.forms ?? {})) {
    if (JSON.stringify(form.lines) !== JSON.stringify(saved?.forms?.[key]?.lines)) answers.push(`Answer to "${form.label}": ${form.lines.join("; ")}`);
  }
  return { words: joined(lines), answers: joined(answers), notes };
}

/** Whether an editor's text is in no note: a new note with words, or an edit that differs from the saved note, emptied too. */
function isUnsaved(typed: string, editingId: string | null, notes: readonly PendingFeedback[]): boolean {
  return typed.trim() !== (notes.find((note) => note.client_id === editingId)?.body ?? "");
}

const draftKey = (sessionId: string): string => `cf-present-draft:${sessionId}`;

/** A draft the service gave that holds something to bring back, or none. */
function usableDraft(draft: Draft | null): Draft | null {
  return draft && Array.isArray(draft.notes) && hasDraft(draft) ? draft : null;
}

/**
 * The service's draft, unless this tab holds words the service never took
 * (a failed save before a reload). Nothing is merged. When no window saved
 * since, this tab's words are the draft, with the pictures and form answers
 * the service kept. When the service moved on since (another window saved,
 * sent or discarded the draft, also from a duplicated tab), the copy is an
 * old copy: shown read-only, never as unsent work, so it is never sent a
 * second time (F2); Edit here loads the saved draft and keeps the copy's
 * words in the block "Not saved from this window". The tab's copy has no
 * pictures.
 */
/** Comparable content of a draft without transient sync or attempt metadata. */
function draftContentKey(draft: Draft): string {
  return JSON.stringify({
    revision: draft.revision ?? null,
    notes: draft.notes.map(withoutPicture),
    verdict: draft.verdict,
    instruction: draft.instruction,
    editor: draft.editor ?? null,
    forms: draft.forms ?? {},
    removed: (draft.removed ?? []).map(({ note, index }) => ({ note: withoutPicture(note), index })),
    notSaved: draft.notSaved ?? "",
    notSavedForms: draft.notSavedForms ?? "",
    verdictCleared: Boolean(draft.verdictCleared),
  });
}

/**
 * Whether the tab's copy and the service's saved draft hold the same content
 * (same words and pictures; when the tab's copy lacks pictures because
 * `writeDraft` strips them, the service's copy still matches and keeps its
 * pictures).
 */
function sameDraftContent(local: Draft, kept: Draft): boolean {
  // The tab's copy never holds a form answer: a side that has none is compared
  // without them, and the service's draft brings them back.
  const bare = Object.keys(local.forms ?? {}).length ? (draft: Draft) => draft : withoutAnswers;
  return draftContentKey(bare(local)) === draftContentKey(bare(kept))
    && local.notes.every((note, index) => holdsNote(kept.notes[index], note))
    && (local.removed ?? []).every(({ note }, index) => holdsNote(kept.removed?.[index]?.note, note));
}

/** Whether two drafts hold the same usable content (both empty counts as matching). */
function draftsMatch(local: Draft | null, saved: Draft | null): boolean {
  const left = usableDraft(local);
  const right = usableDraft(saved);
  if (left === null && right === null) return true;
  if (left === null || right === null) return false;
  return sameDraftContent(left, right);
}

function chooseDraft(stored: StoredDraft<Draft> | null, local: Draft | null): { readonly draft: Draft | null; readonly readOnly: boolean; readonly staleCopy: boolean } {
  if (!stored) return { draft: local, readOnly: false, staleCopy: false };
  const kept = usableDraft(stored.draft);
  // A copy with no mark was saved; once the service has a version, a draft
  // it no longer holds was sent or discarded, and does not come back (4).
  if (!local || local.unsavedSince === undefined) return { draft: kept ?? (stored.version === 0 ? local : null), readOnly: false, staleCopy: false };
  // Compare content first: a goodbye save before reload raises the service
  // version while sessionStorage still holds `unsavedSince`. Matching content
  // is not stale, and returning `kept` preserves the service's pictures.
  if (kept && sameDraftContent(local, kept)) return { draft: kept, readOnly: false, staleCopy: false };
  if (local.unsavedSince !== stored.version) return { draft: local, readOnly: true, staleCopy: true };
  if (!kept) return { draft: local, readOnly: false, staleCopy: false };
  return {
    draft: {
      ...local,
      notes: local.notes.map((note) => (note.excerpt?.image ? note
        : kept.notes.find((saved) => saved.excerpt?.image && saved.client_id === note.client_id && saved.body === note.body) ?? note)),
      ...((local.forms ?? kept.forms) ? { forms: local.forms ?? kept.forms } : {}),
      notSavedForms: kept.notSavedForms!,
    },
    readOnly: false,
    staleCopy: false,
  };
}

function blockExists(root: HTMLElement, blockId: string): boolean {
  return [...root.querySelectorAll<HTMLElement>("[data-cf-block-id]")].some((element) => element.dataset.cfBlockId === blockId);
}

function readDraft(sessionId: string): Draft | null {
  try {
    const stored = JSON.parse(sessionStorage.getItem(draftKey(sessionId)) ?? "null") as Draft | null;
    return stored && Array.isArray(stored.notes) && hasDraft(stored) ? stored : null;
  } catch {
    return null;
  }
}

/** A draft without any form answer: neither the answers themselves nor those in the block of unsaved words. */
function withoutAnswers({ forms: _answers, notSavedForms: _listed, ...rest }: Draft): Draft {
  return rest;
}

// The tab's copy keeps the reviewer's words and anchors, so a reload after a
// failed save brings them back (6). It never holds a form answer, which must
// not enter browser storage (SPC-014), nor a picture of the page: the
// service keeps both (A1, A3).
export function writeDraft(sessionId: string, whole: Draft): void {
  const draft = withoutAnswers(whole);
  if (!hasDraft(draft)) {
    clearDraft(sessionId);
    return;
  }
  try {
    sessionStorage.setItem(draftKey(sessionId), JSON.stringify({
      ...draft,
      notes: draft.notes.map(withoutPicture),
      removed: draft.removed?.map(({ note, index }) => ({ note: withoutPicture(note), index })),
    }));
  } catch {
    // Storage full or unavailable: give up quietly, the notes stay on screen.
  }
}

/** Drops the unsaved mark from the tab's copy once the service holds its words. */
function markTabSaved(sessionId: string): void {
  try {
    const copy = JSON.parse(sessionStorage.getItem(draftKey(sessionId)) ?? "null") as Draft | null;
    if (!copy || copy.unsavedSince === undefined) return;
    const { unsavedSince: _mark, ...saved } = copy;
    sessionStorage.setItem(draftKey(sessionId), JSON.stringify(saved));
  } catch {
    // Storage unavailable: the copy stays as it is.
  }
}

function clearDraft(sessionId: string): void {
  try {
    sessionStorage.removeItem(draftKey(sessionId));
  } catch {
    // Storage unavailable: nothing was kept.
  }
}

// True whether or not the service holds a review sent for the earlier revision.
const VERDICT_CLEARED = "Your verdict for the earlier version does not count for this one.";
const VERDICT_AGAIN = ` ${VERDICT_CLEARED} Choose it again.`;

/** A text without the sentence about a cleared verdict; empty when it was only that. */
function withoutAgain(text: string): string {
  return text === VERDICT_AGAIN.trim() ? "" : text.replace(VERDICT_AGAIN, "");
}

export function draftNotice(draft: Draft | null, revision: number): string | null {
  if (!draft) return null;
  // A draft that names no revision counts as older.
  const older = draft.revision !== revision;
  const from = older && Number.isSafeInteger(draft.revision) ? ` of revision ${draft.revision}` : "";
  const again = (older && draft.verdict) || draft.verdictCleared ? VERDICT_AGAIN : "";
  // A draft may have been sent with its receipt lost: the words say "your
  // draft", never that it was not sent.
  const restored = draft.notes.length || draft.instruction.trim() || draft.editor || (draft.verdict && !older) || Object.keys(draft.forms ?? {}).length;
  if (!restored) return again.trim() || (draft.removed?.length ? "Removed notes can still be brought back with Undo." : null);
  if (!draft.notes.length) return `Restored your draft${from}.${again}`;
  const count = `${draft.notes.length} ${draft.notes.length === 1 ? "note" : "notes"} from your draft`;
  return older
    ? `Restored ${count}${from}. A note on a block that changed may be refused when you submit; edit or remove it then.${again}`
    : `Restored ${count}.${again}`;
}

/**
 * The End review question: what is sent first (released 4.3.0 form), and each
 * form answer or unsaved block that is not sent when the review ends.
 */
function endQuestion(
  notes: number,
  summary: boolean,
  verdict: ReviewVerdict | "",
  verdictCleared: boolean,
  forms: readonly string[],
  sending: readonly string[] = [],
  gone: readonly string[] = [],
  aside = false,
): string {
  const sent = [
    notes ? `${notes} draft ${notes === 1 ? "note" : "notes"}` : "",
    verdict ? `verdict, ${verdictWords(verdict)},` : "",
    summary ? "summary" : "",
  ].filter(Boolean).map((item, i) => (i ? `your ${item}` : item));
  const sentence = sent.length
    ? ` Your ${sent.length > 1 ? `${sent.slice(0, -1).join(", ")} and ${sent.at(-1)}` : sent[0]} ${sent.length > 1 ? "are" : "is"} sent first, then this window closes.`
    : `${verdictCleared ? ` ${VERDICT_CLEARED}` : ""} This window closes and the session ends.`;
  const named = (list: readonly string[]): string => list.map((form) => `"${form}"`).join(", ");
  const one = (list: readonly string[], single: string, many: string): string => (list.length === 1 ? single : many);
  // R6: an answer still on its way, after the page waited for its receipt.
  const onTheWay = sending.length
    ? ` Your ${one(sending, "answer", "answers")} to ${named(sending)} ${one(sending, "has", "have")} no receipt yet. Ending may lose ${one(sending, "it", "them")}.`
    : "";
  // R7: an answer kept for a question this version no longer asks.
  const changed = gone.length
    ? ` Your ${one(gone, "answer", "answers")} to ${named(gone)} ${one(gone, "belongs", "belong")} to a question that changed and cannot be sent. Ending discards ${one(gone, "it", "them")}.`
    : "";
  // The words Edit here kept aside are not sent, and they are not lost.
  const kept = aside ? " The block \"Not saved from this window\" is not sent; it stays with this review until you close it." : "";
  return `End this review?${sentence}${formsNotSent(forms, "Ending discards")}${onTheWay}${changed}${kept}`;
}

/** The Submit question when a form answer is not part of the review (A2). */
function submitQuestion(forms: readonly string[]): string {
  return `Submit this review?${formsNotSent(forms, "The review does not carry")} Send ${forms.length === 1 ? "it" : "them"} with the form's own button.`;
}

function formsNotSent(forms: readonly string[], lead: string): string {
  if (!forms.length) return "";
  const named = forms.map((form) => `"${form}"`).join(", ");
  return ` Your ${forms.length === 1 ? "answer" : "answers"} to ${named} ${forms.length === 1 ? "is" : "are"} not sent. ${lead} ${forms.length === 1 ? "it" : "them"}.`;
}

function noteLimitMessage(limit: number): string {
  return `A review can contain at most ${limit} ${limit === 1 ? "note" : "notes"}.`;
}

function readSections(root: HTMLElement): readonly Section[] {
  return sectionElements(root).map((section) => ({
    id: section.dataset.cfBlockId || section.id,
    label: section.dataset.cfBlockLabel || section.id,
    level: section.parentElement?.closest("section[data-cf-block-id]") ? 3 : 2,
  }));
}

function observeSections(root: HTMLElement, onChange: (id: string) => void): () => void {
  const sections = sectionElements(root);
  if (!sections.length || !("IntersectionObserver" in globalThis)) return () => undefined;
  let frame = 0;
  const update = (): void => {
    frame = 0;
    const floor = document.querySelector(".cf-hint")?.getBoundingClientRect().bottom ?? 56;
    const current = sections.find(section => section.getBoundingClientRect().bottom > floor + 24);
    if (current) onChange(current.id);
  };
  const schedule = (): void => { if (!frame) frame = requestAnimationFrame(update); };
  window.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", schedule);
  update();
  return () => { cancelAnimationFrame(frame); window.removeEventListener("scroll", schedule); window.removeEventListener("resize", schedule); };
}

// A block inside a disclosure or a tab is hidden until opened, so the
// sections list names the disclosure or tabs block only (QA defect 8).
function sectionElements(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>("section[data-cf-block-id][data-cf-block-label]")]
    .filter((section) => !section.parentElement?.closest("details, [role=tabpanel]"));
}

function isEditable(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && Boolean(target.closest("input, textarea, select, [contenteditable='true']"));
}
