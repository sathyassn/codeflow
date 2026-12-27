//! The reviewer's unsent draft, kept with the session (A1).
//!
//! The page saves what the reviewer wrote and has not sent: draft notes with
//! their pictures, the verdict, the summary, the open editor, form answers
//! and removed notes. The service keeps it in `draft.json` in the session's
//! private folder, readable only by its owner, so it outlives the window,
//! `present close`, the end of the owning process and an idle close. The
//! page shapes the draft; the service only bounds it and never logs it.
//!
//! Every save names the version it was based on. A save on an older version
//! is refused with the current draft, so a second window of the same review
//! never replaces the first one's work without the page knowing. Once the
//! review is sent or the reviewer discards it, the page saves an empty
//! draft: the words go, and the version stays so that no window can mistake
//! a later draft for the one it last saw.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    error::{PresentError, Result},
    responses::{Ledger, ResponseEvent, SessionReopenedRecord},
    state::{
        json_file_bytes, now_unix, read_state_bytes, write_json_atomic, SessionStatus,
        SessionStore,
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
}

/// What a save did.
#[derive(Debug, Clone, PartialEq)]
pub enum DraftSave {
    /// Stored as this version.
    Saved { version: u64 },
    /// Another window saved after the version this save was based on;
    /// nothing was written. Carries the current draft.
    Conflict(StoredDraft),
}

impl SessionStore {
    /// The session's draft, or version 0 with none when nothing was saved.
    pub fn load_draft(&self, id: Uuid) -> Result<StoredDraft> {
        let _lock = self.lock_session(id)?;
        self.load(id)?;
        self.read_draft_unlocked(id)
    }

    /// Saves `draft` (or the empty draft for `None`) if `base_version` is
    /// the current version. A closed session still takes a save: the words
    /// are the reviewer's, and the same review shows them when opened again.
    pub fn save_draft(
        &self,
        id: Uuid,
        base_version: u64,
        draft: Option<serde_json::Value>,
    ) -> Result<DraftSave> {
        let draft = draft.filter(has_words);
        if let Some(value) = &draft {
            if !value.is_object() {
                return Err(PresentError::InvalidRequest(
                    "a draft is a JSON object".to_string(),
                ));
            }
        }
        let _lock = self.lock_session(id)?;
        self.load(id)?;
        let current = self.read_draft_unlocked(id)?;
        if current.version != base_version {
            return Ok(DraftSave::Conflict(current));
        }
        if draft.is_none() && current.draft.is_none() {
            return Ok(DraftSave::Saved {
                version: current.version,
            });
        }
        let version = current.version.saturating_add(1);
        let stored = StoredDraft {
            schema_version: 1,
            version,
            saved_at_unix: now_unix()?,
            draft,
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
        serde_json::Value::Null => false,
        serde_json::Value::Object(members) => members.values().any(has_words),
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => false,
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
            store.save_draft(id, 0, Some(draft.clone())).unwrap(),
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
        assert!(!store.reopen_for_draft(id).unwrap(), "a closed review with no draft opened again");
        assert_eq!(store.load(id).unwrap().status, SessionStatus::Closed);

        store
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "Not sent."})))
            .unwrap();
        assert!(store.reopen_for_draft(id).unwrap());
        let session = store.load(id).unwrap();
        assert_eq!((session.status, session.closed_at_unix), (SessionStatus::Active, None));
        let lines = store
            .feedback_lines(id, &crate::delivery::EventFilter::default())
            .unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line.kind == crate::delivery::EventKind::SessionReopened),
            "the agent was not told the session opened again"
        );
        assert!(!store.reopen_for_draft(id).unwrap(), "an open session opened again");
        assert_eq!(
            store.load_draft(id).unwrap().draft,
            Some(serde_json::json!({"instruction": "Not sent."}))
        );
    }

    /// R8: with the project over its size bound, as saved drafts can make
    /// it, the review still opens again and the agent is told.
    #[test]
    fn a_review_with_a_draft_opens_again_with_no_room_left() {
        let (_root, mut store, id) = store_with_session();
        store
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "x".repeat(400_000)})))
            .unwrap();
        store.close(id).unwrap();
        let used = crate::state::directory_size_bounded(store.root(), u64::MAX - 1).unwrap();
        store.set_max_project_bytes(used / 2);

        assert!(store.reopen_for_draft(id).unwrap(), "the review was refused for room");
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
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "x".repeat(400_000)})))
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
        assert!(sent.is_ok(), "the saved draft was refused for room: {sent:?}");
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
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "Not sent."})))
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
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "Not sent."})))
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
    fn a_save_on_an_older_version_is_refused_with_the_current_draft() {
        let (_root, store, id) = store_with_session();
        let first = serde_json::json!({"notes": [{"client_id": "a", "body": "From window one."}]});
        store.save_draft(id, 0, Some(first.clone())).unwrap();
        let second = serde_json::json!({"notes": [{"client_id": "b", "body": "From window two."}]});
        match store.save_draft(id, 0, Some(second)).unwrap() {
            DraftSave::Conflict(current) => {
                assert_eq!(current.version, 1);
                assert_eq!(current.draft, Some(first.clone()));
            }
            DraftSave::Saved { .. } => panic!("the later save replaced the other window's draft"),
        }
        assert_eq!(store.load_draft(id).unwrap().draft, Some(first));
    }

    #[test]
    fn a_sent_or_discarded_draft_keeps_no_words_and_keeps_its_version() {
        let (_root, store, id) = store_with_session();
        store
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "Words."})))
            .unwrap();
        assert_eq!(
            store
                .save_draft(id, 1, Some(serde_json::json!({"notes": [], "instruction": " "})))
                .unwrap(),
            DraftSave::Saved { version: 2 }
        );
        let stored = store.load_draft(id).unwrap();
        assert_eq!((stored.version, stored.draft), (2, None));
        assert!(!store.holds_unsent_draft_unlocked(id).unwrap());
        let raw = std::fs::read_to_string(store.draft_path(id)).unwrap();
        assert!(!raw.contains("Words."), "the discarded words stayed on disk");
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
            store.save_draft(id, 0, Some(spread)),
            Err(PresentError::InvalidRequest(_))
        ));
        assert_eq!(store.load_draft(id).unwrap().version, 0);

        let fits = serde_json::json!({"instruction": "x".repeat(MAX_DRAFT_BYTES - 200)});
        assert_eq!(
            store.save_draft(id, 0, Some(fits.clone())).unwrap(),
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
            .save_draft(id, 0, Some(serde_json::json!({"instruction": "Private."})))
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(store.draft_path(id)).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "the draft is readable by others: {mode:o}");
        }
        let large = serde_json::json!({"instruction": "x".repeat(MAX_DRAFT_BYTES)});
        assert!(matches!(
            store.save_draft(id, 1, Some(large)),
            Err(PresentError::InvalidRequest(_))
        ));
        assert!(matches!(
            store.save_draft(id, 1, Some(serde_json::json!(["not", "an", "object"]))),
            Err(PresentError::InvalidRequest(_))
        ));
    }
}
