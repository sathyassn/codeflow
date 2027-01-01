//! The reviewer's unsent draft, kept with the session (A1).
//!
//! The page saves what the reviewer wrote and has not sent: draft notes with
//! their pictures, the verdict, the summary, the open editor, form answers
//! and removed notes. The service keeps it in `draft.json` in the session's
//! private folder, readable only by its owner, so it outlives the window,
//! `present close`, the end of the owning process and an idle close. The
//! page shapes the draft; the service only bounds it and never logs it.
//!
//! One window writes. Loading only reads. A window becomes the writer when
//! no window writes (none holds the writer, or the one that did has not
//! been heard from for [`WRITER_LEASE_SECONDS`]), or when the reviewer
//! chooses "Edit here", never by loading while another window still writes.
//! A save, a review, a thread change and the end of the review from any
//! other window are refused under the session lock, and that window turns
//! read-only. Nothing of one window is ever merged into, sent with or
//! cleared by another. A save on an older version from the writer itself is
//! a save whose answer was lost: it is answered with the current version,
//! and the page saves again. A draft names the send id of the review it is
//! about to send; storing that review takes the draft away in the same
//! step, so the words never come back to be sent twice. Once the review is
//! sent or the reviewer discards it, the page saves an empty draft: the
//! words go, and the version stays.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    error::{PresentError, Result},
    responses::{Ledger, ResponseEvent, SessionReopenedRecord},
    state::{
        json_file_bytes, now_unix, read_state_bytes, write_json_atomic, SessionStatus, SessionStore,
    },
};

/// The largest draft the page may save: a full review with its pictures,
/// form answers and removed notes, with room for the JSON around them.
pub const MAX_DRAFT_BYTES: usize = 1024 * 1024;
/// The bound on `draft.json` as written and as read back: the draft and its
/// envelope, counted in the exact bytes of the file.
const MAX_DRAFT_FILE_BYTES: u64 = (MAX_DRAFT_BYTES as u64) + 4096;
const DRAFT_FILE: &str = "draft.json";

/// A draft as stored: its version and what the page saved, or `None` once
/// the review was sent or discarded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredDraft {
    pub schema_version: u32,
    pub version: u64,
    pub saved_at_unix: u64,
    pub draft: Option<serde_json::Value>,
    /// The window that writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer: Option<Uuid>,
    /// When the writer was last heard from: a save or its check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer_seen_unix: Option<u64>,
    /// The event id of the review the page is about to send with these words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_id: Option<Uuid>,
    /// The version at which storing a review last took the draft; a goodbye
    /// based on any older version belongs to before that submit and is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_version: Option<u64>,
}

/// How long a writer that is not heard from keeps the writing: a window
/// checks every 20 seconds while open, and a hidden tab may run its timers
/// once a minute. A closing window gives the writing up at once.
pub const WRITER_LEASE_SECONDS: u64 = 90;
/// A check refreshes the writer's time on disk at most this often.
const WRITER_TOUCH_SECONDS: u64 = 10;

impl StoredDraft {
    /// Whether no window writes this draft at `now`.
    #[must_use]
    pub fn writer_free(&self, now: u64) -> bool {
        self.writer.is_none()
            || self
                .writer_seen_unix
                .is_none_or(|seen| now.saturating_sub(seen) > WRITER_LEASE_SECONDS)
    }
}

/// Who asks for a change to the review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// The agent or the command line, which no window rule binds.
    Agent,
    /// A page, by the writer id it holds, if any.
    Window(Option<Uuid>),
}

/// What a save did.
#[derive(Debug, Clone, PartialEq)]
pub enum DraftSave {
    /// Stored as this version.
    Saved { version: u64 },
    /// Another window writes now; nothing was written.
    OtherWindow,
    /// This window writes, but its save was based on an older version: an
    /// earlier save arrived and its answer was lost. Nothing was written;
    /// the page saves again on `version`.
    Stale { version: u64 },
    /// The review this save was about to send is stored already, so its
    /// words were not kept: the draft is empty at `version`.
    AlreadySent { version: u64 },
}

impl SessionStore {
    /// The session's draft, or version 0 with none when nothing was saved.
    /// Loading only reads: it never changes which window writes.
    pub fn load_draft(&self, id: Uuid) -> Result<StoredDraft> {
        let _lock = self.lock_session(id)?;
        self.load(id)?;
        self.read_draft_unlocked(id)
    }

    /// Makes a window the writer and returns the draft with its new writer
    /// id, which its saves and changes carry. Without `force` (a window
    /// that opens) it takes the writing only when no window writes, and
    /// returns `None` otherwise; with `force` (Edit here) it always does.
    pub fn claim_draft(&self, id: Uuid, force: bool) -> Result<Option<(StoredDraft, Uuid)>> {
        self.claim_draft_as(id, force, None)
    }

    /// Like [`Self::claim_draft`], accepting a page-generated writer id so
    /// that a repeated claim from the same page (for example after a 5-second
    /// browser abort while waiting on a lock) is idempotent instead of locking
    /// the page out behind its own unseen writer.
    pub fn claim_draft_as(
        &self,
        id: Uuid,
        force: bool,
        requested_writer: Option<Uuid>,
    ) -> Result<Option<(StoredDraft, Uuid)>> {
        // Hold the project mutation lock before the session lock, matching
        // every other atomic writer so project-wide temp cleanup and size
        // scans cannot race with `.draft.json.<uuid>.tmp`.
        let _project_lease = self.lock_project_mutation()?;
        let _lock = self.lock_session(id)?;
        self.load(id)?;
        let mut stored = self.read_draft_unlocked(id)?;
        let now = now_unix()?;
        let same_writer = requested_writer.is_some() && stored.writer == requested_writer;
        if !force && !stored.writer_free(now) && !same_writer {
            return Ok(None);
        }
        let writer = requested_writer.unwrap_or_else(Uuid::new_v4);
        stored.writer = Some(writer);
        stored.writer_seen_unix = Some(now);
        write_json_atomic(&self.draft_path(id), &stored)?;
        Ok(Some((stored, writer)))
    }

    /// Whether `writer` still writes this session's draft; when it does, it
    /// is counted as heard from now.
    pub fn touch_draft_writer(&self, id: Uuid, writer: Uuid) -> Result<bool> {
        let _project_lease = self.lock_project_mutation()?;
        let _lock = self.lock_session(id)?;
        self.load(id)?;
        let mut stored = self.read_draft_unlocked(id)?;
        if stored.writer != Some(writer) {
            return Ok(false);
        }
        let now = now_unix()?;
        if stored
            .writer_seen_unix
            .is_none_or(|seen| now.saturating_sub(seen) >= WRITER_TOUCH_SECONDS)
        {
            stored.writer_seen_unix = Some(now);
            write_json_atomic(&self.draft_path(id), &stored)?;
        }
        Ok(true)
    }

    /// A closing window gives the writing up, so the next window to open
    /// writes at once.
    pub fn release_draft_writer(&self, id: Uuid, writer: Uuid) -> Result<()> {
        let _project_lease = self.lock_project_mutation()?;
        let _lock = self.lock_session(id)?;
        self.load(id)?;
        let mut stored = self.read_draft_unlocked(id)?;
        if stored.writer != Some(writer) {
            return Ok(());
        }
        stored.writer = None;
        stored.writer_seen_unix = None;
        write_json_atomic(&self.draft_path(id), &stored)
    }

    /// Refuses a change from a window that does not write, for a caller
    /// that holds the session lock: the check and the change are one step.
    /// A window passes when it holds the writing, or when no window does.
    pub(crate) fn require_writer_unlocked(&self, id: Uuid, caller: Caller) -> Result<()> {
        let Caller::Window(writer) = caller else {
            return Ok(());
        };
        match self.read_draft_unlocked(id)?.writer {
            Some(current) if Some(current) != writer => Err(PresentError::OtherWindow),
            _ => Ok(()),
        }
    }

    /// The review with event id `event_id` is stored: the draft that was
    /// about to send it goes in the same step, for a caller that holds the
    /// session lock. A draft with any other send id stays. Returns the new
    /// draft version when the draft was taken, or `None` when it stayed.
    pub(crate) fn take_sent_draft_unlocked(&self, id: Uuid, event_id: Uuid) -> Result<Option<u64>> {
        let stored = self.read_draft_unlocked(id)?;
        if stored.send_id != Some(event_id) {
            return Ok(None);
        }
        let version = stored.version.saturating_add(1);
        let taken = StoredDraft {
            version,
            saved_at_unix: now_unix()?,
            draft: None,
            send_id: None,
            submitted_version: Some(version),
            ..stored
        };
        write_json_atomic(&self.draft_path(id), &taken)?;
        Ok(Some(version))
    }

    /// Claims the draft and saves `draft` at once, for tests that play one window.
    #[cfg(test)]
    pub(crate) fn save_draft_claimed(
        &self,
        id: Uuid,
        base_version: u64,
        draft: Option<serde_json::Value>,
    ) -> Result<DraftSave> {
        let (_, writer) = self
            .claim_draft(id, true)?
            .expect("a forced claim takes the writing");
        self.save_draft(id, writer, base_version, draft, None)
    }

    /// Saves `draft` (or the empty draft for `None`) if `writer` is the
    /// window that writes and `base_version` is the current version, with
    /// the send id of the review the page is about to send. A closed
    /// session still takes a save: the words are the reviewer's, and the
    /// same review shows them when opened again.
    pub fn save_draft(
        &self,
        id: Uuid,
        writer: Uuid,
        base_version: u64,
        draft: Option<serde_json::Value>,
        send_id: Option<Uuid>,
    ) -> Result<DraftSave> {
        self.save_draft_with_goodbye(id, writer, base_version, draft, send_id, false)
    }

    /// Saves `draft` and, when `goodbye` is true, releases the writer in the
    /// same atomic write under the same locks. A goodbye from the current live
    /// writer is accepted even if an earlier in-flight save of that same
    /// writer raised `current.version` meanwhile, so a late save cannot
    /// overwrite it after release. A goodbye never passes for a foreign,
    /// released or expired writer, or over a closed or submitted review.
    pub fn save_draft_with_goodbye(
        &self,
        id: Uuid,
        writer: Uuid,
        base_version: u64,
        draft: Option<serde_json::Value>,
        send_id: Option<Uuid>,
        goodbye: bool,
    ) -> Result<DraftSave> {
        let draft = draft.filter(has_words);
        if let Some(value) = &draft {
            if !value.is_object() {
                return Err(PresentError::InvalidRequest(
                    "a draft is a JSON object".to_string(),
                ));
            }
        }
        let _project_lease = self.lock_project_mutation()?;
        let _lock = self.lock_session(id)?;
        let session = self.load(id)?;
        if goodbye && session.status != SessionStatus::Active {
            return Err(PresentError::SessionClosed(id.to_string()));
        }
        let current = self.read_draft_unlocked(id)?;
        let now = now_unix()?;
        if current.writer != Some(writer) || (goodbye && current.writer_free(now)) {
            return Ok(DraftSave::OtherWindow);
        }
        if goodbye {
            if base_version > current.version {
                return Ok(DraftSave::Stale {
                    version: current.version,
                });
            }
            if current
                .submitted_version
                .is_some_and(|submitted| base_version < submitted)
            {
                return Ok(DraftSave::AlreadySent {
                    version: current.version,
                });
            }
        } else if current.version != base_version {
            return Ok(DraftSave::Stale {
                version: current.version,
            });
        }
        let mut draft = draft;
        let mut send_id = draft.as_ref().and(send_id);
        // The review these words were about to send is stored already: its
        // answer was lost. They are not kept to be sent a second time.
        let already_sent = match send_id {
            Some(event_id) => self.read_events_unlocked(id)?.iter().any(|event| {
                matches!(event, crate::state::FeedbackEvent::Received { envelope, .. } if envelope.event_id == event_id)
            }),
            None => false,
        };
        if already_sent {
            if goodbye {
                return Ok(DraftSave::AlreadySent {
                    version: current.version,
                });
            }
            draft = None;
            send_id = None;
        }
        if draft.is_none() && current.draft.is_none() {
            if already_sent {
                return Ok(DraftSave::AlreadySent {
                    version: current.version,
                });
            }
            if goodbye {
                let released = StoredDraft {
                    writer: None,
                    writer_seen_unix: None,
                    ..current
                };
                write_json_atomic(&self.draft_path(id), &released)?;
            }
            return Ok(DraftSave::Saved {
                version: current.version,
            });
        }
        let version = current.version.saturating_add(1);
        let stored = StoredDraft {
            schema_version: 1,
            version,
            saved_at_unix: now,
            draft,
            writer: if goodbye { None } else { Some(writer) },
            writer_seen_unix: if goodbye { None } else { Some(now) },
            send_id,
            submitted_version: current.submitted_version,
        };
        // The bound is on the bytes of the file as written, the same bound
        // the read takes, so every draft accepted can be read back.
        let size = json_file_bytes(&stored)?;
        if size > MAX_DRAFT_FILE_BYTES {
            return Err(PresentError::InvalidRequest(format!(
                "the draft takes {size} bytes on disk; at most {MAX_DRAFT_FILE_BYTES} can be saved"
            )));
        }
        write_json_atomic(&self.draft_path(id), &stored)?;
        if already_sent {
            return Ok(DraftSave::AlreadySent { version });
        }
        Ok(DraftSave::Saved { version })
    }

    /// Opens a closed session again when it holds an unsent draft, so the
    /// same review shows the draft and can send it (`present show`). The
    /// agent reads a `session_reopened` line in the v2 stream first. Returns
    /// whether the session was opened again; an active session, or a closed
    /// one with no draft, is left as it is.
    pub fn reopen_for_draft(&self, id: Uuid) -> Result<bool> {
        let _project_lease = self.prepare_control_mutation()?;
        let _lock = self.lock_session(id)?;
        let mut session = self.load(id)?;
        if session.status != SessionStatus::Closed || !self.holds_unsent_draft_unlocked(id)? {
            return Ok(false);
        }
        let now = now_unix()?;
        // The review opens first and takes no room check (R8): saved drafts
        // can fill the project bound, and opening must never be refused.
        session.status = SessionStatus::Active;
        session.closed_at_unix = None;
        session.updated_at_unix = now;
        self.write_session_unlocked(id, &session, false)?;
        let mut ledger = Ledger::open(self.responses_path(id)?, id)?;
        let sequence = ledger.next_sequence();
        if let Err(error) = ledger.append(
            self,
            ResponseEvent::SessionReopened(SessionReopenedRecord {
                sequence,
                reopened_id: Uuid::new_v4(),
                session_id: id,
                revision: session.current_revision,
                at_unix: now,
            }),
        ) {
            // The review is open all the same; the agent learns it from
            // `present list`, and the cause is named here.
            eprintln!("present: session {id} is open again, but its session_reopened event was not written: {error}");
        }
        Ok(true)
    }

    /// Like [`Self::reopen_for_draft`], first waiting at most `wait` for any
    /// closing service (for example after owner exit) to release its
    /// `.service.lock` lease while the session is still marked closed. If the
    /// closing service does not exit in time, returns
    /// [`PresentError::ServiceUnavailable`] without reopening the session.
    pub fn reopen_for_draft_after_exit(&self, id: Uuid, wait: std::time::Duration) -> Result<bool> {
        let session = self.load(id)?;
        if session.status != SessionStatus::Closed || !self.holds_unsent_draft(id)? {
            return Ok(false);
        }
        if !self.wait_for_service_exit(id, wait)? {
            return Err(PresentError::ServiceUnavailable(format!(
                "session {id} is closed, but its previous service did not exit within {} s",
                wait.as_secs()
            )));
        }
        self.reopen_for_draft(id)
    }

    /// Whether the session holds a saved draft, for the idle rule: a
    /// session with one is not closed for idleness.
    pub fn holds_unsent_draft(&self, id: Uuid) -> Result<bool> {
        let _lock = self.lock_session(id)?;
        self.holds_unsent_draft_unlocked(id)
    }

    /// Whether the session holds words the reviewer has not sent. Read
    /// without the session lock by a caller that holds it.
    pub(crate) fn holds_unsent_draft_unlocked(&self, id: Uuid) -> Result<bool> {
        Ok(self.read_draft_unlocked(id)?.draft.is_some())
    }

    fn read_draft_unlocked(&self, id: Uuid) -> Result<StoredDraft> {
        let path = self.draft_path(id);
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StoredDraft {
                    schema_version: 1,
                    version: 0,
                    saved_at_unix: 0,
                    draft: None,
                    writer: None,
                    writer_seen_unix: None,
                    send_id: None,
                    submitted_version: None,
                });
            }
            Err(error) => return Err(PresentError::io(&path, error)),
            Ok(_) => {}
        }
        let stored: StoredDraft =
            serde_json::from_slice(&read_state_bytes(&path, MAX_DRAFT_FILE_BYTES)?)?;
        if stored.schema_version != 1 {
            return Err(PresentError::CorruptState(format!(
                "{} has schema version {}; this build reads version 1",
                path.display(),
                stored.schema_version
            )));
        }
        Ok(stored)
    }

    fn draft_path(&self, id: Uuid) -> std::path::PathBuf {
        self.session_dir(id).join(DRAFT_FILE)
    }
}

/// A draft the page sent with nothing in it is stored as no draft. The page
/// decides what counts; an object with no members, or only empty members,
/// holds nothing.
fn has_words(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(members) => members.values().any(has_words),
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Block, ParsedDocument, PresentationDocument, Provenance};

    fn store_with_session() -> (tempfile::TempDir, SessionStore, Uuid) {
        let temp = tempfile::tempdir().unwrap();
        let store = SessionStore::at_root(temp.path().join("project"), "key".to_string()).unwrap();
        let session = store
            .create(ParsedDocument::Supported(PresentationDocument {
                summary: None,
                schema_version: 1,
                title: "Review".to_string(),
                language: None,
                provenance: Provenance::default(),
                blocks: vec![Block::Narrative {
                    id: "intro".to_string(),
                    markdown: "Hello".to_string(),
                }],
            }))
            .unwrap();
        (temp, store, session.id)
    }

    #[test]
    fn a_draft_outlives_close_and_comes_back_from_the_folder() {
        let (_root, store, id) = store_with_session();
        let draft = serde_json::json!({"notes": [{"client_id": "a", "body": "Keep me."}], "verdict": "approve"});
        assert_eq!(
            store
                .save_draft_claimed(id, 0, Some(draft.clone()))
                .unwrap(),
            DraftSave::Saved { version: 1 }
        );
        store.close(id).unwrap();
        let loaded = store.load_draft(id).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.draft, Some(draft));
        assert!(store.holds_unsent_draft_unlocked(id).unwrap());
    }

    /// Before A1 a closed review could not be opened again, so its draft
    /// was out of reach; now `present show` opens it and the agent sees why.
    #[test]
    fn a_closed_review_with_a_draft_opens_again_and_tells_the_agent() {
        let (_root, store, id) = store_with_session();
        store.close(id).unwrap();
        assert!(
            !store.reopen_for_draft(id).unwrap(),
            "a closed review with no draft opened again"
        );
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Closed);

        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Not sent."})))
            .unwrap();
        assert!(store.reopen_for_draft(id).unwrap());
        let session = store.load(id).unwrap();
        assert_eq!(
            (session.status, session.closed_at_unix),
            (SessionStatus::Active, None)
        );
        let lines = store
            .feedback_lines(id, &crate::delivery::EventFilter::default())
            .unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line.kind == crate::delivery::EventKind::SessionReopened),
            "the agent was not told the session opened again"
        );
        assert!(
            !store.reopen_for_draft(id).unwrap(),
            "an open session opened again"
        );
        assert_eq!(
            store.load_draft(id).unwrap().draft,
            Some(serde_json::json!({"instruction": "Not sent."}))
        );
    }

    /// Point 12: when a service closes a session (for example after owner
    /// exit) and is still releasing `.service.lock`, `reopen_for_draft_after_exit`
    /// waits for the lease to clear before reopening so `present show` can start
    /// a fresh service without colliding with the exiting one.
    #[test]
    fn reopen_for_draft_after_exit_waits_for_closing_service_lease() {
        let (_root, store, id) = store_with_session();
        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Keep me."})))
            .unwrap();
        let lease = store.acquire_service_lease(id).unwrap();
        store.close(id).unwrap();

        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            drop(lease);
        });
        assert!(store
            .reopen_for_draft_after_exit(id, std::time::Duration::from_secs(60))
            .unwrap());
        releaser.join().unwrap();
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Active);
        let next_lease = store.acquire_service_lease(id).unwrap();
        drop(next_lease);
    }

    /// Point 12: if the previous service never releases `.service.lock` before
    /// the deadline, `reopen_for_draft_after_exit` refuses without flipping the
    /// closed session back to active or writing a `session_reopened` event.
    #[test]
    fn reopen_for_draft_after_exit_refuses_without_reopening_when_service_stays_running() {
        let (_root, store, id) = store_with_session();
        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Keep me."})))
            .unwrap();
        let _lease = store.acquire_service_lease(id).unwrap();
        store.close(id).unwrap();

        let err = store
            .reopen_for_draft_after_exit(id, std::time::Duration::from_millis(120))
            .unwrap_err();
        assert!(
            matches!(err, PresentError::ServiceUnavailable(_)),
            "unexpected error: {err:?}"
        );
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Closed);
        let lines = store
            .feedback_lines(id, &crate::delivery::EventFilter::default())
            .unwrap();
        assert!(
            !lines
                .iter()
                .any(|line| line.kind == crate::delivery::EventKind::SessionReopened),
            "a refused reopen must not append session_reopened"
        );
    }

    /// R8: with the project over its size bound, as saved drafts can make
    /// it, the review still opens again and the agent is told.
    #[test]
    fn a_review_with_a_draft_opens_again_with_no_room_left() {
        let (_root, mut store, id) = store_with_session();
        store
            .save_draft_claimed(
                id,
                0,
                Some(serde_json::json!({"instruction": "x".repeat(400_000)})),
            )
            .unwrap();
        store.close(id).unwrap();
        let used = crate::state::directory_size_bounded(store.root(), u64::MAX - 1).unwrap();
        store.set_max_project_bytes(used / 2);

        assert!(
            store.reopen_for_draft(id).unwrap(),
            "the review was refused for room"
        );
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Active);
        let lines = store
            .feedback_lines(id, &crate::delivery::EventFilter::default())
            .unwrap();
        assert!(lines
            .iter()
            .any(|line| line.kind == crate::delivery::EventKind::SessionReopened));
    }

    /// P3: before the repair a review opened again over the room bound
    /// could not send its draft: the project room check refused the review.
    #[test]
    fn a_saved_draft_is_sent_with_no_room_left() {
        let (_root, mut store, id) = store_with_session();
        store
            .save_draft_claimed(
                id,
                0,
                Some(serde_json::json!({"instruction": "x".repeat(400_000)})),
            )
            .unwrap();
        store.close(id).unwrap();
        let used = crate::state::directory_size_bounded(store.root(), u64::MAX - 1).unwrap();
        store.set_max_project_bytes(used / 2);
        assert!(store.reopen_for_draft(id).unwrap());

        let sent = store.append_feedback(crate::state::FeedbackEnvelope {
            event_id: Uuid::new_v4(),
            session_id: id,
            revision: 1,
            actor: "operator".to_string(),
            verdict: crate::state::FeedbackVerdict::Approve,
            instruction: Some("Sent from the draft.".to_string()),
            notes: Vec::new(),
            created_at_unix: 0,
        });
        assert!(
            sent.is_ok(),
            "the saved draft was refused for room: {sent:?}"
        );
    }

    /// P4: the reopening line keeps the ledger's hard bound, so the ledger
    /// stays readable, and every other line leaves room for it.
    #[test]
    fn the_reopening_line_fits_the_room_kept_for_it_and_never_passes_the_bound() {
        use crate::responses::fault::lower_bounds;

        // Three lines: no room for an answer and its two state lines besides
        // the three kept for a reopening, but room for the reopening itself.
        let (_root, store, id) = store_with_session();
        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Not sent."})))
            .unwrap();
        store.close(id).unwrap();
        lower_bounds(Some(3), None);
        assert!(store.reopen_for_draft(id).unwrap());
        let lines = store
            .feedback_lines(id, &crate::delivery::EventFilter::default())
            .unwrap();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.kind == crate::delivery::EventKind::SessionReopened)
                .count(),
            1
        );

        // Two lines cannot hold the reopening and its state lines: the review
        // opens all the same, the line is not written, and the ledger reads.
        let (_root, store, id) = store_with_session();
        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Not sent."})))
            .unwrap();
        store.close(id).unwrap();
        lower_bounds(Some(2), None);
        assert!(store.reopen_for_draft(id).unwrap());
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Active);
        assert!(store
            .feedback_lines(id, &crate::delivery::EventFilter::default())
            .unwrap()
            .is_empty());
        lower_bounds(None, None);
    }

    #[test]
    fn a_window_opened_to_look_never_takes_the_writing() {
        // Before the repair the second window's load took the writing and
        // the first window's next save was refused, so its words were lost.
        let (_root, store, id) = store_with_session();
        let (_, first) = store
            .claim_draft(id, false)
            .unwrap()
            .expect("no window writes yet");
        let words = serde_json::json!({"notes": [{"client_id": "a", "body": "From window one."}]});
        assert_eq!(
            store
                .save_draft(id, first, 0, Some(words.clone()), None)
                .unwrap(),
            DraftSave::Saved { version: 1 }
        );
        // A second window loads, and asks for the writing only if free.
        assert_eq!(store.load_draft(id).unwrap().writer, Some(first));
        assert!(store.claim_draft(id, false).unwrap().is_none());
        assert!(store.touch_draft_writer(id, first).unwrap());
        let more = serde_json::json!({"notes": [{"client_id": "a", "body": "Still window one."}]});
        assert_eq!(
            store
                .save_draft(id, first, 1, Some(more.clone()), None)
                .unwrap(),
            DraftSave::Saved { version: 2 }
        );

        // Edit here takes the writing; the first window is then refused.
        let (loaded, second) = store.claim_draft(id, true).unwrap().unwrap();
        assert_eq!((loaded.version, loaded.draft), (2, Some(more)));
        assert!(!store.touch_draft_writer(id, first).unwrap());
        assert_eq!(
            store.save_draft(id, first, 2, Some(words), None).unwrap(),
            DraftSave::OtherWindow
        );

        // A writer not heard from for the lease, or one that closed, leaves
        // the writing free.
        let mut stored = store.load_draft(id).unwrap();
        stored.writer_seen_unix = Some(now_unix().unwrap() - WRITER_LEASE_SECONDS - 1);
        write_json_atomic(&store.draft_path(id), &stored).unwrap();
        let (_, third) = store
            .claim_draft(id, false)
            .unwrap()
            .expect("the lease ran out");
        assert!(!store.touch_draft_writer(id, second).unwrap());
        store.release_draft_writer(id, third).unwrap();
        assert!(store.claim_draft(id, false).unwrap().is_some());
    }

    #[test]
    fn a_save_whose_answer_was_lost_is_saved_again() {
        // Before the repair the writer's next save was called another window.
        let (_root, store, id) = store_with_session();
        let (_, writer) = store.claim_draft(id, false).unwrap().unwrap();
        let first = serde_json::json!({"instruction": "First."});
        assert_eq!(
            store.save_draft(id, writer, 0, Some(first), None).unwrap(),
            DraftSave::Saved { version: 1 }
        );
        // The answer was lost: the page still thinks version 0.
        let next = serde_json::json!({"instruction": "First, then more."});
        assert_eq!(
            store
                .save_draft(id, writer, 0, Some(next.clone()), None)
                .unwrap(),
            DraftSave::Stale { version: 1 }
        );
        assert_eq!(
            store
                .save_draft(id, writer, 1, Some(next.clone()), None)
                .unwrap(),
            DraftSave::Saved { version: 2 }
        );
        assert_eq!(store.load_draft(id).unwrap().draft, Some(next));
    }

    fn review(id: Uuid, event_id: Uuid) -> crate::state::FeedbackEnvelope {
        crate::state::FeedbackEnvelope {
            event_id,
            session_id: id,
            revision: 1,
            actor: "operator".to_string(),
            verdict: crate::state::FeedbackVerdict::Approve,
            instruction: None,
            notes: Vec::new(),
            created_at_unix: 0,
        }
    }

    #[test]
    fn a_window_that_does_not_write_changes_nothing() {
        // Before the repair a review, a thread change and the end of the
        // review were taken from any window.
        let (_root, store, id) = store_with_session();
        let (_, writer) = store.claim_draft(id, false).unwrap().unwrap();
        let other = Some(Uuid::new_v4());
        for caller in [Caller::Window(other), Caller::Window(None)] {
            assert!(matches!(
                store.append_feedback_from(review(id, Uuid::new_v4()), caller),
                Err(PresentError::OtherWindow)
            ));
            assert!(matches!(
                store.close_from(id, caller),
                Err(PresentError::OtherWindow)
            ));
        }
        assert!(store.events(id).unwrap().is_empty());
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Active);
        let sent = store
            .append_feedback_from(review(id, Uuid::new_v4()), Caller::Window(Some(writer)))
            .unwrap();
        assert!(sent.created);
        // The agent is bound by no window.
        store.close_from(id, Caller::Agent).unwrap();
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Closed);
    }

    #[test]
    fn a_stored_review_takes_its_draft_and_a_second_send_says_already_sent() {
        // Before the repair the draft outlived the stored review, so a
        // window that never heard the answer showed the words again.
        let (_root, store, id) = store_with_session();
        let (_, writer) = store.claim_draft(id, false).unwrap().unwrap();
        let event_id = Uuid::new_v4();
        store
            .save_draft(
                id,
                writer,
                0,
                Some(serde_json::json!({"instruction": "Once."})),
                Some(event_id),
            )
            .unwrap();
        let caller = Caller::Window(Some(writer));
        assert!(
            store
                .append_feedback_from(review(id, event_id), caller)
                .unwrap()
                .created
        );
        assert_eq!(store.load_draft(id).unwrap().draft, None);
        assert!(
            !store
                .append_feedback_from(review(id, event_id), caller)
                .unwrap()
                .created
        );
        assert_eq!(store.events(id).unwrap().len(), 1);
        // A later save of the same words, with the same send id, keeps nothing.
        assert_eq!(
            store
                .save_draft(
                    id,
                    writer,
                    2,
                    Some(serde_json::json!({"instruction": "Once."})),
                    Some(event_id)
                )
                .unwrap(),
            DraftSave::AlreadySent { version: 2 }
        );
        assert_eq!(store.load_draft(id).unwrap().draft, None);
    }

    #[test]
    fn storing_the_review_takes_the_draft_that_sends_it() {
        // Before the repair the draft outlived the stored review, so a page
        // that never heard the answer showed the words again to send twice.
        let (_root, store, id) = store_with_session();
        let (_, writer) = store.claim_draft(id, false).unwrap().unwrap();
        let send_id = Uuid::new_v4();
        let words = serde_json::json!({"instruction": "Sent once."});
        store
            .save_draft(id, writer, 0, Some(words.clone()), Some(send_id))
            .unwrap();
        let other = Uuid::new_v4();
        {
            let _lock = store.lock_session(id).unwrap();
            assert_eq!(store.take_sent_draft_unlocked(id, other).unwrap(), None);
        }
        assert_eq!(store.load_draft(id).unwrap().draft, Some(words));
        {
            let _lock = store.lock_session(id).unwrap();
            assert_eq!(
                store.take_sent_draft_unlocked(id, send_id).unwrap(),
                Some(2)
            );
        }
        let taken = store.load_draft(id).unwrap();
        assert_eq!((taken.version, taken.draft, taken.send_id), (2, None, None));
        assert_eq!(taken.writer, Some(writer));
    }

    #[test]
    fn a_sent_or_discarded_draft_keeps_no_words_and_keeps_its_version() {
        let (_root, store, id) = store_with_session();
        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Words."})))
            .unwrap();
        assert_eq!(
            store
                .save_draft_claimed(
                    id,
                    1,
                    Some(serde_json::json!({"notes": [], "instruction": " "}))
                )
                .unwrap(),
            DraftSave::Saved { version: 2 }
        );
        let stored = store.load_draft(id).unwrap();
        assert_eq!((stored.version, stored.draft), (2, None));
        assert!(!store.holds_unsent_draft_unlocked(id).unwrap());
        let raw = std::fs::read_to_string(store.draft_path(id)).unwrap();
        assert!(
            !raw.contains("Words."),
            "the discarded words stayed on disk"
        );
    }

    /// R1: the bound counted compact JSON while the file is pretty JSON, so a
    /// draft under the bound could be written larger than the read accepts.
    #[test]
    fn every_accepted_draft_reads_back() {
        let (_root, store, id) = store_with_session();
        // About 600 KB as compact JSON, over 2 MB as the file writes it.
        let spread = serde_json::json!({"notes": vec![0; 300_000]});
        assert!(serde_json::to_vec(&spread).unwrap().len() < MAX_DRAFT_BYTES);
        assert!(matches!(
            store.save_draft_claimed(id, 0, Some(spread)),
            Err(PresentError::InvalidRequest(_))
        ));
        assert_eq!(store.load_draft(id).unwrap().version, 0);

        let fits = serde_json::json!({"instruction": "x".repeat(MAX_DRAFT_BYTES - 200)});
        assert_eq!(
            store.save_draft_claimed(id, 0, Some(fits.clone())).unwrap(),
            DraftSave::Saved { version: 1 }
        );
        let written = std::fs::metadata(store.draft_path(id)).unwrap().len();
        assert!(written <= MAX_DRAFT_FILE_BYTES, "{written} bytes written");
        assert_eq!(store.load_draft(id).unwrap().draft, Some(fits));
    }

    #[test]
    fn the_draft_file_is_private_and_bounded() {
        let (_root, store, id) = store_with_session();
        store
            .save_draft_claimed(id, 0, Some(serde_json::json!({"instruction": "Private."})))
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.draft_path(id))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "the draft is readable by others: {mode:o}");
        }
        // The bound is on the file as written, envelope included (7b9fabe5b).
        let large = serde_json::json!({
            "instruction": "x".repeat(usize::try_from(MAX_DRAFT_FILE_BYTES).unwrap())
        });
        assert!(matches!(
            store.save_draft_claimed(id, 1, Some(large)),
            Err(PresentError::InvalidRequest(_))
        ));
        assert_eq!(store.load_draft(id).unwrap().version, 1);
        assert!(matches!(
            store.save_draft_claimed(id, 1, Some(serde_json::json!(["not", "an", "object"]))),
            Err(PresentError::InvalidRequest(_))
        ));
    }

    #[test]
    fn draft_mutations_hold_the_project_mutation_lock() {
        use fs2::FileExt as _;
        use std::sync::mpsc;
        use std::time::Duration;

        // Each mutator writes `.draft.json.<uuid>.tmp` inside `sessions/<id>/`.
        // Holding `.create.lock` as `create()` does must block every one of
        // them so project-wide temp cleanup and size scans cannot race with an
        // in-flight atomic write.
        fn assert_blocked_until_released(
            lock_path: &std::path::Path,
            op: impl FnOnce() + Send + 'static,
        ) {
            // Windows locks only a handle opened for reading or writing, and
            // append alone is neither. The store opens this file with read.
            let lease = std::fs::OpenOptions::new()
                .create(true)
                .read(true)
                .append(true)
                .open(lock_path)
                .unwrap();
            lease.lock_exclusive().unwrap();
            let (tx, rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                op();
                tx.send(()).unwrap();
            });
            assert!(
                rx.recv_timeout(Duration::from_millis(80)).is_err(),
                "draft mutation proceeded while the project mutation lock was held"
            );
            drop(lease);
            rx.recv_timeout(Duration::from_secs(60))
                .expect("draft mutation did not complete after the project lock was released");
            handle.join().unwrap();
        }

        let (_root, store, id) = store_with_session();
        let lock_path = store.root().join("sessions").join(".create.lock");

        let store_claim = store.clone();
        assert_blocked_until_released(&lock_path, move || {
            store_claim.claim_draft(id, true).unwrap().unwrap();
        });
        let writer = store.load_draft(id).unwrap().writer.unwrap();

        let store_save = store.clone();
        assert_blocked_until_released(&lock_path, move || {
            assert_eq!(
                store_save
                    .save_draft(
                        id,
                        writer,
                        0,
                        Some(serde_json::json!({"instruction": "Locked."})),
                        None,
                    )
                    .unwrap(),
                DraftSave::Saved { version: 1 }
            );
        });

        let store_touch = store.clone();
        assert_blocked_until_released(&lock_path, move || {
            assert!(store_touch.touch_draft_writer(id, writer).unwrap());
        });

        let store_release = store.clone();
        assert_blocked_until_released(&lock_path, move || {
            store_release.release_draft_writer(id, writer).unwrap();
        });
    }

    #[test]
    fn concurrent_draft_saves_and_session_creates_do_not_race_on_temp_files() {
        use std::sync::{Arc, Barrier};

        let (_root, store, id) = store_with_session();
        let (_, writer) = store.claim_draft(id, true).unwrap().unwrap();
        let barrier = Arc::new(Barrier::new(2));

        let save_store = store.clone();
        let save_barrier = Arc::clone(&barrier);
        let saver = std::thread::spawn(move || {
            save_barrier.wait();
            for version in 0_u64..40 {
                let saved = save_store
                    .save_draft(
                        id,
                        writer,
                        version,
                        Some(serde_json::json!({"instruction": format!("Draft {version}")})),
                        None,
                    )
                    .unwrap();
                assert_eq!(
                    saved,
                    DraftSave::Saved {
                        version: version + 1
                    }
                );
            }
        });

        let create_store = store.clone();
        let create_barrier = Arc::clone(&barrier);
        let creator = std::thread::spawn(move || {
            create_barrier.wait();
            for index in 0..10 {
                create_store
                    .create(ParsedDocument::Supported(PresentationDocument {
                        summary: None,
                        schema_version: 1,
                        title: format!("Concurrent {index}"),
                        language: None,
                        provenance: Provenance::default(),
                        blocks: vec![Block::Narrative {
                            id: "intro".to_string(),
                            markdown: "Hello".to_string(),
                        }],
                    }))
                    .unwrap();
            }
        });

        saver.join().unwrap();
        creator.join().unwrap();
        assert_eq!(store.load_draft(id).unwrap().version, 40);
    }
}
