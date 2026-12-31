//! The answer ledger `responses.jsonl` (SPC-014 B6, B7, B8, I4).
//!
//! Answers and amendments are appended to `responses.jsonl` in the session
//! directory, beside the v1 `events.jsonl`, which keeps its exact shape, and
//! so are the `delivered` line of each answer and the `acknowledged` line of
//! each answer or review the agent acknowledges (`delivery.rs`). The
//! ledger lives in the private local session store, owner-only like the rest
//! of it, and is never written into the repository (B7). A session with no
//! answer has no ledger file.
//!
//! Append rule (I4): each event is one line, written with its newline in one
//! write and synced before the receipt is returned, under the session lock.
//! A failed write is cut back to the previous length. When the ledger is
//! opened, a final line without the committing LF is a
//! torn append from a crash: it is truncated under the lock. Its request
//! never got a receipt, so the page's retry appends it again. Any other line
//! that does not parse, or a ledger whose sequence, ids, amendments or
//! delivery states do not hold together, is corrupt state and is never
//! rewritten.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{
    error::{PresentError, Result},
    form::{AnswerRequest, AnswerSubmission, FormView, Outcome, QuestionSnapshot},
    limits,
    state::{
        now_unix, open_private_append, open_private_rw, RevisionContent, SessionStatus,
        SessionStore,
    },
};

/// The ledger's file name in the session directory.
pub const RESPONSES_FILE: &str = "responses.jsonl";

/// Who wrote an answer: always the reviewer, derived by the server (B6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Operator,
    Agent,
}

/// An `answer` or `amendment` line of I4, without its `event` tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerRecord {
    pub sequence: u64,
    pub answer_id: Uuid,
    pub request_id: Uuid,
    pub payload_digest: String,
    pub session_id: Uuid,
    pub revision: u64,
    pub form_id: String,
    pub form_digest: String,
    pub outcome: Outcome,
    pub values: Map<String, Value>,
    pub rationales: BTreeMap<String, String>,
    /// A decline's reason, when the reviewer gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub question: QuestionSnapshot,
    pub actor: Actor,
    pub created_at_unix: u64,
    /// An amendment's original answer; absent on an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amends: Option<Uuid>,
}

/// A `delivered` or `acknowledged` line of I4, without its `event` tag: the
/// state an event reached, by its id. Delivery names an answer or an
/// amendment (a review's delivery stays in `events.jsonl`); acknowledgment
/// names a delivered answer, amendment or review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateRecord {
    pub sequence: u64,
    pub target: Uuid,
    pub at_unix: u64,
}

/// Common, revision-bound fields of a conversation transition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadTransition {
    pub sequence: u64,
    pub target: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<Uuid>,
    pub revision: u64,
    pub actor: Actor,
    pub at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplyRecord {
    pub reply_id: Uuid,
    pub text: String,
    #[serde(flatten)]
    pub transition: ThreadTransition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReopenRecord {
    pub reopen_id: Uuid,
    #[serde(flatten)]
    pub transition: ThreadTransition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TombstoneRecord {
    pub tombstone_id: Uuid,
    #[serde(flatten)]
    pub transition: ThreadTransition,
}

/// One line of `responses.jsonl` (I4). Later event kinds (replies, reopens,
/// tombstones) extend the enum additively.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ResponseEvent {
    Answer(AnswerRecord),
    Amendment(AnswerRecord),
    Delivered(StateRecord),
    Acknowledged(StateRecord),
    Reply(ReplyRecord),
    Reopen(ReopenRecord),
    Tombstone(TombstoneRecord),
    SessionReopened(SessionReopenedRecord),
}

/// `present show` opened a closed session again because it holds a draft
/// the reviewer has not sent (A1). The agent reads it in the v2 stream: the
/// session takes feedback again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionReopenedRecord {
    pub sequence: u64,
    pub reopened_id: Uuid,
    pub session_id: Uuid,
    pub revision: u64,
    pub at_unix: u64,
}

impl ResponseEvent {
    /// The answer an `answer` or `amendment` line holds.
    #[must_use]
    pub const fn answer(&self) -> Option<&AnswerRecord> {
        match self {
            Self::Answer(record) | Self::Amendment(record) => Some(record),
            _ => None,
        }
    }

    #[must_use]
    pub(crate) const fn transition(&self) -> Option<&ThreadTransition> {
        match self {
            Self::Reply(r) => Some(&r.transition),
            Self::Reopen(r) => Some(&r.transition),
            Self::Tombstone(r) => Some(&r.transition),
            _ => None,
        }
    }
    pub(crate) const fn thread_id(&self) -> Option<Uuid> {
        match self {
            Self::Reply(r) => Some(r.reply_id),
            Self::Reopen(r) => Some(r.reopen_id),
            Self::Tombstone(r) => Some(r.tombstone_id),
            _ => None,
        }
    }
    #[must_use]
    pub const fn sequence(&self) -> u64 {
        match self {
            Self::Answer(record) | Self::Amendment(record) => record.sequence,
            Self::Delivered(record) | Self::Acknowledged(record) => record.sequence,
            Self::Reply(r) => r.transition.sequence,
            Self::Reopen(r) => r.transition.sequence,
            Self::Tombstone(r) => r.transition.sequence,
            Self::SessionReopened(r) => r.sequence,
        }
    }
}

/// The receipt `POST /app/api/answers` returns (I4, HTTP 200).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerReceipt {
    pub answer_id: Uuid,
    pub request_id: Uuid,
    pub sequence: u64,
    pub revision: u64,
    pub form_id: String,
    /// Always `stored`: the answer is durable in the ledger.
    pub state: String,
    /// True when the receipt is the original one, returned again for a
    /// retry of the same request and payload.
    pub replayed: bool,
    pub stored_at_unix: u64,
}

impl AnswerReceipt {
    fn of(record: &AnswerRecord, replayed: bool) -> Self {
        Self {
            answer_id: record.answer_id,
            request_id: record.request_id,
            sequence: record.sequence,
            revision: record.revision,
            form_id: record.form_id.clone(),
            state: "stored".to_string(),
            replayed,
            stored_at_unix: record.created_at_unix,
        }
    }
}

/// The ledger of one session, read under the caller's session lock.
pub(crate) struct Ledger {
    path: PathBuf,
    session_id: Uuid,
    pub(crate) events: Vec<ResponseEvent>,
    length: u64,
    /// Whether the file exists; a failed first append removes the file it
    /// created, so the store is as it was.
    exists: bool,
}

impl Ledger {
    /// Reads the ledger, truncating a torn final line. The caller holds the
    /// session lock. An absent file is an empty ledger.
    pub(crate) fn open(path: PathBuf, session_id: Uuid) -> Result<Self> {
        let mut file = match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    path,
                    session_id,
                    events: Vec::new(),
                    length: 0,
                    exists: false,
                });
            }
            Err(error) => return Err(PresentError::io(&path, error)),
            Ok(_) => open_private_rw(&path)?,
        };
        let length = file
            .metadata()
            .map_err(|error| PresentError::io(&path, error))?
            .len();
        if length > max_log_bytes() {
            return Err(PresentError::CorruptState(format!(
                "{} exceeds the {} byte ledger bound",
                path.display(),
                max_log_bytes()
            )));
        }
        let mut bytes = Vec::new();
        std::io::Read::by_ref(&mut file)
            .take(max_log_bytes() + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| PresentError::io(&path, error))?;
        if bytes.len() as u64 != length {
            return Err(PresentError::CorruptState(format!(
                "{} changed while it was read",
                path.display()
            )));
        }
        let (events, keep) = parse_ledger(&path, &bytes)?;
        let keep = keep as u64;
        if keep < length {
            file.set_len(keep)
                .and_then(|()| file.sync_data())
                .map_err(|error| PresentError::io(&path, error))?;
        }
        validate_ledger(&path, &events, session_id)?;
        Ok(Self {
            path,
            session_id,
            events,
            length: keep,
            exists: true,
        })
    }

    /// Syncs the ledger file, so every line in it is durable.
    pub(crate) fn sync(&self) -> Result<()> {
        let file = open_private_rw(&self.path)?;
        #[cfg(test)]
        if fault::sync_fails() {
            return Err(PresentError::io(
                &self.path,
                std::io::Error::other("injected sync failure"),
            ));
        }
        file.sync_data()
            .map_err(|error| PresentError::io(&self.path, error))
    }

    /// The state lines each stored event still needs and has not written:
    /// an answer or amendment its delivered and acknowledged lines (two, one
    /// or none), a review of `reviews` its acknowledged line (one or none; a
    /// review's delivery is kept in `events.jsonl`). The ledger keeps this
    /// room free under both bounds, so no stored event is stranded.
    fn open_reservations(&self, reviews: &[Uuid]) -> HashMap<Uuid, usize> {
        let mut open: HashMap<Uuid, usize> = reviews.iter().map(|review| (*review, 1)).collect();
        for event in &self.events {
            match event {
                ResponseEvent::Answer(record) | ResponseEvent::Amendment(record) => {
                    open.insert(record.answer_id, 2);
                }
                ResponseEvent::Reopen(r) => {
                    open.insert(r.reopen_id, 2);
                }
                ResponseEvent::Tombstone(r) => {
                    open.insert(r.tombstone_id, 2);
                }
                ResponseEvent::SessionReopened(r) => {
                    open.insert(r.reopened_id, 2);
                }
                ResponseEvent::Reply(_) => {}
                ResponseEvent::Delivered(state) | ResponseEvent::Acknowledged(state) => {
                    if let Some(left) = open.get_mut(&state.target) {
                        *left = left.saturating_sub(1);
                    }
                }
            }
        }
        open
    }

    /// Whether a line of `line_bytes` (none for `None`) fits with `kept`
    /// state lines of room left free under both bounds.
    fn fits(&self, line_bytes: Option<u64>, kept: usize) -> Result<()> {
        let lines = self.events.len() + usize::from(line_bytes.is_some()) + kept;
        let room = if kept > 0 { KEPT_ROOM } else { "" };
        if lines > max_events() {
            return Err(PresentError::ServiceUnavailable(format!(
                "the answer ledger holds at most {} lines{room}",
                max_events()
            )));
        }
        if self.length + line_bytes.unwrap_or(0) + kept as u64 * STATE_LINE_BYTES > max_log_bytes()
        {
            return Err(PresentError::ServiceUnavailable(format!(
                "the answer ledger reached its {} byte bound{room}",
                max_log_bytes()
            )));
        }
        Ok(())
    }

    /// [`Self::fits`], leaving room besides for one `session_reopened` line
    /// and its delivered and acknowledged lines (P4).
    fn fits_keeping_reopen_room(&self, line_bytes: Option<u64>, kept: usize) -> Result<()> {
        let lines = self.events.len() + usize::from(line_bytes.is_some()) + kept + 3;
        if lines > max_events() {
            return Err(PresentError::ServiceUnavailable(format!(
                "the answer ledger holds at most {} lines{KEPT_ROOM}",
                max_events()
            )));
        }
        let bytes = self.length
            + line_bytes.unwrap_or(0)
            + (kept as u64 + 2) * STATE_LINE_BYTES
            + REOPEN_LINE_BYTES;
        if bytes > max_log_bytes() {
            return Err(PresentError::ServiceUnavailable(format!(
                "the answer ledger reached its {} byte bound{KEPT_ROOM}",
                max_log_bytes()
            )));
        }
        Ok(())
    }

    /// A new review is admitted only when the room for its acknowledgment
    /// is free besides the room every stored answer and review keeps. The
    /// caller holds the session lock and passes the reviews already stored.
    pub(crate) fn admit_review(&self, reviews: &[Uuid]) -> Result<()> {
        let reserved: usize = self.open_reservations(reviews).values().sum();
        self.fits_keeping_reopen_room(None, reserved + 1)
    }

    pub(crate) fn next_sequence(&self) -> u64 {
        self.events.len() as u64 + 1
    }

    fn by_request(&self, request_id: Uuid) -> Option<&AnswerRecord> {
        self.events
            .iter()
            .filter_map(ResponseEvent::answer)
            .find(|record| record.request_id == request_id)
    }

    /// One form digest holds at most one original answer (B6): a second is
    /// refused with what a reload shows, so the page can show it and offer a
    /// correction: the original answer (what `amends` names), the latest
    /// answer or correction, and that latest record's state (C120-1).
    fn check_no_answer(&self, form_id: &str, form_digest: &str) -> Result<()> {
        let answers = crate::delivery::form_answers_of(&self.events);
        match answers.get(&(form_id.to_string(), form_digest.to_string())) {
            None => Ok(()),
            Some(stored) => Err(PresentError::review(
                "answer_exists",
                format!(
                    "form {form_id} already has an answer; send a correction with amends naming {}",
                    stored.original
                ),
                serde_json::json!({
                    "answer_id": stored.original,
                    "latest_answer_id": stored.latest,
                    "state": stored.status.page_state(),
                }),
            )),
        }
    }

    /// An amendment names an original answer of the same form (B6).
    fn check_amendment(&self, amends: Uuid, form_id: &str) -> Result<()> {
        let refuse = |message: &str| {
            PresentError::review(
                "invalid_amendment",
                message,
                serde_json::json!({ "amends": amends }),
            )
        };
        match self.events.iter().find(|event| {
            event
                .answer()
                .is_some_and(|record| record.answer_id == amends)
        }) {
            Some(ResponseEvent::Answer(original)) if original.form_id == form_id => Ok(()),
            Some(ResponseEvent::Answer(_)) => Err(refuse("amends names an answer to another form")),
            Some(ResponseEvent::Amendment(_)) => Err(refuse(
                "amends names an amendment; an amendment names the original answer",
            )),
            _ => Err(refuse("amends names no answer in this session")),
        }
    }

    /// Writes one event with its newline in one write at the end of the
    /// ledger and syncs; on a failure the ledger is cut back. When the cut
    /// fails too, the line stays whole or torn: no receipt was given, the
    /// next open cuts a torn line, and a resend with the same request id
    /// replays a whole one, so a resend is always safe.
    ///
    /// Each stored answer keeps room for its delivered and acknowledged
    /// lines, and each stored review for its acknowledged line: an answer or
    /// amendment is admitted only when its own room fits too, and a state
    /// line that draws on its event's room needs only the bounds themselves,
    /// so capacity never strands an accepted answer or review (R120-1,
    /// C120-2). A review's room is kept when the review is stored.
    pub(crate) fn append(&mut self, store: &SessionStore, event: ResponseEvent) -> Result<()> {
        let open = self.open_reservations(&review_ids(store, self.session_id)?);
        let reserved: usize = open.values().sum();
        let kept = match &event {
            ResponseEvent::Answer(_)
            | ResponseEvent::Amendment(_)
            | ResponseEvent::Reopen(_)
            | ResponseEvent::Tombstone(_)
            | ResponseEvent::SessionReopened(_) => reserved + 2,
            ResponseEvent::Delivered(state) | ResponseEvent::Acknowledged(state)
                if open.get(&state.target).copied().unwrap_or(0) > 0 =>
            {
                0
            }
            ResponseEvent::Reply(_)
            | ResponseEvent::Delivered(_)
            | ResponseEvent::Acknowledged(_) => reserved,
        };
        let mut line = serde_json::to_vec(&event)?;
        if line.len() as u64 > limits::MAX_RESPONSE_RECORD_BYTES {
            return Err(PresentError::InvalidDocument(format!(
                "an answer record exceeds {} bytes",
                limits::MAX_RESPONSE_RECORD_BYTES
            )));
        }
        line.push(b'\n');
        let grown = self.length + line.len() as u64;
        let reopening = matches!(event, ResponseEvent::SessionReopened(_));
        // The hard bound holds for every line, the reading bound included
        // (P4). Every other line leaves room for one reopening and its two
        // state lines, so opening a review again for its draft fits; a state
        // line that draws on its own event's room needs only the bound.
        let draws_own_room = matches!(
            event,
            ResponseEvent::Delivered(_) | ResponseEvent::Acknowledged(_)
        ) && kept == 0;
        if reopening || draws_own_room {
            self.fits(Some(line.len() as u64), kept)?;
        } else {
            self.fits_keeping_reopen_room(Some(line.len() as u64), kept)?;
        }
        // Saved drafts count against the project bound, so the reopening
        // takes no project room check (A1, R8): it is one short line.
        if !reopening {
            store.enforce_retention_unlocked()?;
            // A project bound too small for this line and the control reserve is
            // capacity too, whatever the shared check calls it.
            store
                .ensure_project_capacity_unlocked(line.len() as u64, true)
                .map_err(|error| match error {
                    PresentError::InvalidDocument(reason) => {
                        PresentError::ServiceUnavailable(reason)
                    }
                    other => other,
                })?;
        }
        let mut file = open_private_append(&self.path)?;
        #[cfg(test)]
        crash::interrupt(&mut file, &line);
        if let Err(error) = write_line(&mut file, &line) {
            if cut_back(&file, self.length).is_ok() && !self.exists {
                let _ = std::fs::remove_file(&self.path);
            }
            return Err(PresentError::io(&self.path, error));
        }
        self.exists = true;
        self.length = grown;
        self.events.push(event);
        Ok(())
    }
}

/// The most bytes a `delivered` or `acknowledged` line takes with its
/// newline: its largest sequence and time come to 136. Each stored answer
/// keeps this much room twice under the byte bound, each review once.
pub(crate) const STATE_LINE_BYTES: u64 = 136;

/// The most bytes a `session_reopened` line takes with its newline: two ids,
/// its largest sequence, revision and time come to under 256 (P4).
pub(crate) const REOPEN_LINE_BYTES: u64 = 256;

/// Why a bound refuses a line while the ledger may still have room: that
/// room is kept for the answers it already holds.
const KEPT_ROOM: &str = ", with room kept to deliver and acknowledge each stored answer and review";

/// The event ids of the session's reviews, read under the caller's lock.
fn review_ids(store: &SessionStore, session_id: Uuid) -> Result<Vec<Uuid>> {
    Ok(reviews_of(&store.read_events_unlocked(session_id)?))
}

/// The event ids of the reviews among `events.jsonl` events.
pub(crate) fn reviews_of(events: &[crate::state::FeedbackEvent]) -> Vec<Uuid> {
    events
        .iter()
        .filter_map(|event| match event {
            crate::state::FeedbackEvent::Received { envelope, .. } => Some(envelope.event_id),
            _ => None,
        })
        .collect()
}

/// The ledger's line bound. Only a test can lower it, on its own thread:
/// the override lives in the test-only `fault` module.
fn max_events() -> usize {
    #[cfg(test)]
    if let Some(events) = fault::lowered_events() {
        return events;
    }
    limits::MAX_RESPONSE_EVENTS
}

/// The ledger's byte bound, lowered only by a test as `max_events` is.
fn max_log_bytes() -> u64 {
    #[cfg(test)]
    if let Some(bytes) = fault::lowered_log_bytes() {
        return bytes;
    }
    limits::MAX_RESPONSE_LOG_BYTES
}

fn write_line(file: &mut File, line: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(error) = fault::on_write(file, line) {
        return Err(error);
    }
    file.write_all(line).and_then(|()| file.sync_data())
}

fn cut_back(file: &File, length: u64) -> std::io::Result<()> {
    #[cfg(test)]
    if fault::cut_back_fails() {
        return Err(std::io::Error::other("injected cut-back failure"));
    }
    file.set_len(length).and_then(|()| file.sync_data())
}

/// Splits the ledger into its events and the byte length to keep. A final
/// line without LF is an uncommitted tail. Every LF-terminated record must
/// parse, including the final one; invalid or oversized records are corruption.
fn parse_ledger(path: &Path, bytes: &[u8]) -> Result<(Vec<ResponseEvent>, usize)> {
    let mut events = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let Some(offset) = bytes[start..].iter().position(|byte| *byte == b'\n') else {
            return Ok((events, start));
        };
        let end = start + offset;
        let line = &bytes[start..end];
        if line.len() as u64 > limits::MAX_RESPONSE_RECORD_BYTES {
            return Err(PresentError::CorruptState(format!(
                "{} response record exceeds its bound",
                path.display()
            )));
        }
        let event = serde_json::from_slice::<ResponseEvent>(line).map_err(|error| {
            PresentError::CorruptState(format!(
                "{} line {} is not a response record: {error}",
                path.display(),
                events.len() + 1
            ))
        })?;
        events.push(event);
        start = end + 1;
    }
    Ok((events, start))
}

/// The ledger holds together: sequences count from 1, each answer and
/// request id is used once, each amendment names an earlier original answer
/// of its form, each answer is delivered at most once and after it was
/// stored, and each event is acknowledged at most once, an answer only after
/// its delivery. An acknowledgment of an id that is no answer names a review,
/// which `events.jsonl` holds; the store checked it when it wrote the line.
fn validate_ledger(path: &Path, events: &[ResponseEvent], session_id: Uuid) -> Result<()> {
    let corrupt = |message: String| {
        Err(PresentError::CorruptState(format!(
            "{}: {message}",
            path.display()
        )))
    };
    if events.len() > max_events() {
        return corrupt(format!("more than {} lines", max_events()));
    }
    let mut identities = HashSet::new();
    let mut answers = HashSet::new();
    let mut requests = HashSet::new();
    let mut delivered = HashSet::new();
    let mut acknowledged = HashSet::new();
    for (index, event) in events.iter().enumerate() {
        let line = index + 1;
        if event.sequence() != line as u64 {
            return corrupt(format!("line {line} has sequence {}", event.sequence()));
        }
        let record = match event {
            ResponseEvent::Reply(_) | ResponseEvent::Reopen(_) | ResponseEvent::Tombstone(_) => {
                let transition = event.transition().expect("thread transition");
                if transition.revision == 0
                    || !identities.insert(event.thread_id().expect("thread id"))
                {
                    return corrupt(format!("line {line} has an invalid transition"));
                }
                if let ResponseEvent::Reply(reply) = event {
                    if reply.text.trim().is_empty()
                        || reply.text.len() > crate::limits::MAX_REPLY_TEXT_BYTES
                        || transition.actor != Actor::Agent
                    {
                        return corrupt(format!("line {line} has an invalid reply"));
                    }
                    // Replies are never delivered back to the agent.
                    // Agent output has no delivery reservation.
                } else {
                    if transition.actor != Actor::Operator
                        || matches!(event, ResponseEvent::Tombstone(_) if transition.note_id.is_none())
                    {
                        return corrupt(format!("line {line} has an invalid actor or note"));
                    }
                    answers.insert(event.thread_id().expect("thread id"));
                }
                continue;
            }
            ResponseEvent::SessionReopened(r) => {
                if r.session_id != session_id
                    || r.revision == 0
                    || !identities.insert(r.reopened_id)
                {
                    return corrupt(format!("line {line} has an invalid reopening"));
                }
                // Delivered and acknowledged as an answer is.
                answers.insert(r.reopened_id);
                continue;
            }
            ResponseEvent::Answer(record) | ResponseEvent::Amendment(record) => record,
            ResponseEvent::Delivered(state) => {
                if !answers.contains(&state.target) || !delivered.insert(state.target) {
                    return corrupt(format!(
                        "line {line} delivers no stored answer, or one already delivered"
                    ));
                }
                continue;
            }
            ResponseEvent::Acknowledged(state) => {
                let undelivered_answer =
                    answers.contains(&state.target) && !delivered.contains(&state.target);
                if undelivered_answer || !acknowledged.insert(state.target) {
                    return corrupt(format!(
                        "line {line} acknowledges an undelivered answer, or an event again"
                    ));
                }
                continue;
            }
        };
        if record.session_id != session_id {
            return corrupt(format!("line {line} names another session"));
        }
        if !identities.insert(record.answer_id)
            || !answers.insert(record.answer_id)
            || !requests.insert(record.request_id)
        {
            return corrupt(format!("line {line} reuses an answer or request id"));
        }
        let original_of_form = |amends: Uuid| {
            events[..index].iter().any(|earlier| {
                matches!(earlier, ResponseEvent::Answer(original)
                    if original.answer_id == amends && original.form_id == record.form_id)
            })
        };
        match (event, record.amends) {
            (ResponseEvent::Answer(_), None) => {}
            (ResponseEvent::Amendment(_), Some(amends)) if original_of_form(amends) => {}
            _ => {
                return corrupt(format!(
                    "line {line} is an answer that amends, or an amendment of no original answer of its form"
                ));
            }
        }
    }
    Ok(())
}

impl SessionStore {
    /// Stores an answer or an amendment from the body of `POST
    /// /app/api/answers` (B6), or returns the original receipt for a retry
    /// of the same request id and payload. The 64 KiB bound is checked
    /// before anything else; the actor and the time are the server's.
    ///
    /// Order: body, session, request id (so a retry whose first response
    /// was lost replays even after a newer revision), session state,
    /// revision, form, form digest, an existing original answer, amendment,
    /// values.
    pub fn submit_answer(&self, session_id: Uuid, body: &[u8]) -> Result<AnswerReceipt> {
        let submission = AnswerSubmission::parse(body)?;
        let request = &submission.request;
        if request.session_id != session_id {
            return Err(crate::form::invalid_answer(
                "session_id does not name this session",
                &[],
            ));
        }
        let _project_lease = self.prepare_control_mutation()?;
        let _lock = self.lock_session(session_id)?;
        let session = self.load(session_id)?;
        let mut ledger = Ledger::open(self.responses_path(session_id)?, session_id)?;
        if let Some(existing) = ledger.by_request(request.request_id) {
            if existing.payload_digest == submission.payload_digest {
                // The line may be one whose sync failed: it is durable, and
                // its receipt given, only after a sync succeeds (I4).
                ledger.sync()?;
                return Ok(AnswerReceipt::of(existing, true));
            }
            return Err(PresentError::review(
                "request_id_conflict",
                format!(
                    "request {} was already used for a different answer",
                    request.request_id
                ),
                serde_json::json!({ "request_id": request.request_id }),
            ));
        }
        if session.status != SessionStatus::Active {
            return Err(PresentError::SessionClosed(session_id.to_string()));
        }
        let current = self.revision(session_id, session.current_revision)?;
        let form = current_form(&current.content, session.current_revision, request)?;
        let form_digest = form.digest();
        match request.amends {
            Some(amends) => ledger.check_amendment(amends, &request.form_id)?,
            None => ledger.check_no_answer(&request.form_id, &form_digest)?,
        }
        form.validate_answer(request)?;
        let record = AnswerRecord {
            sequence: ledger.next_sequence(),
            answer_id: Uuid::new_v4(),
            request_id: request.request_id,
            payload_digest: submission.payload_digest.clone(),
            session_id,
            revision: request.revision,
            form_id: request.form_id.clone(),
            form_digest,
            outcome: request.outcome,
            values: request.values.clone(),
            rationales: request.rationales.clone(),
            reason: request.reason.clone(),
            question: form.snapshot(),
            actor: Actor::Operator,
            created_at_unix: now_unix()?,
            amends: request.amends,
        };
        let receipt = AnswerReceipt::of(&record, false);
        ledger.append(
            self,
            if record.amends.is_some() {
                ResponseEvent::Amendment(record)
            } else {
                ResponseEvent::Answer(record)
            },
        )?;
        Ok(receipt)
    }

    /// Every answer and amendment of a session, in ledger order. Reading
    /// repairs a torn final line under the session lock, as every open does.
    pub fn responses(&self, session_id: Uuid) -> Result<Vec<ResponseEvent>> {
        let _lock = self.lock_session(session_id)?;
        self.load(session_id)?;
        Ok(crate::conversation::public_responses(
            &Ledger::open(self.responses_path(session_id)?, session_id)?.events,
        ))
    }

    pub(crate) fn responses_path(&self, session_id: Uuid) -> Result<PathBuf> {
        self.ensure_session_layout(session_id)?;
        Ok(self.session_dir(session_id).join(RESPONSES_FILE))
    }
}

/// The form the request names in the current revision: a request for an
/// older revision is stale (with what the page needs to confirm it), then
/// the form must exist and its digest match.
fn current_form<'a>(
    content: &'a RevisionContent,
    current_revision: u64,
    request: &AnswerRequest,
) -> Result<FormView<'a>> {
    let document = match content {
        RevisionContent::Supported { document } => Some(document),
        RevisionContent::Unsupported { .. } | RevisionContent::Retired { .. } => None,
    };
    let form = document.and_then(|document| {
        document
            .walk()
            .into_iter()
            .find(|block| block.id() == request.form_id)
            .and_then(FormView::of)
    });
    if request.revision != current_revision {
        let mut details = serde_json::json!({
            "current_revision": current_revision,
            "form_present": form.is_some(),
        });
        if let Some(form) = &form {
            details["current_form_digest"] = Value::String(form.digest());
        }
        return Err(PresentError::review(
            "stale_revision",
            format!(
                "the answer names revision {} but revision {current_revision} is current; confirm it against the current revision",
                request.revision
            ),
            details,
        ));
    }
    let Some(form) = form else {
        return Err(PresentError::review(
            "unknown_form",
            format!(
                "revision {} has no form {:?}",
                request.revision, request.form_id
            ),
            serde_json::json!({ "form_id": request.form_id }),
        ));
    };
    if request.form_digest != form.digest() {
        return Err(PresentError::review(
            "form_digest_mismatch",
            "the form digest is not the digest of this form at this revision",
            serde_json::json!({}),
        ));
    }
    Ok(form)
}

/// Test-only store faults for the next append on this thread: a write
/// that fails part way, or a sync that fails after the whole line was
/// written and whose cut back fails too, leaving the line in the file;
/// ledger syncs before a replay that fail a given number of times; and
/// lowered ledger bounds.
// The service tests that inject write and sync faults run on Unix only.
#[cfg(test)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) mod fault {
    use std::cell::Cell;

    #[derive(Debug, Clone, Copy)]
    pub(crate) enum Fault {
        WriteFails { written: usize },
        SyncFailsLineStays,
    }

    thread_local! {
        static NEXT: Cell<Option<Fault>> = const { Cell::new(None) };
        static CUT_BACK_FAILS: Cell<bool> = const { Cell::new(false) };
        static SYNC_FAILURES: Cell<u32> = const { Cell::new(0) };
        static EVENTS: Cell<Option<usize>> = const { Cell::new(None) };
        static LOG_BYTES: Cell<Option<u64>> = const { Cell::new(None) };
    }

    /// Lowers the ledger's line and byte bounds on this thread, so a test
    /// reaches them without 100,000 lines or 64 MiB; `None` restores one.
    pub(crate) fn lower_bounds(events: Option<usize>, log_bytes: Option<u64>) {
        EVENTS.set(events);
        LOG_BYTES.set(log_bytes);
    }

    pub(super) fn lowered_events() -> Option<usize> {
        EVENTS.get()
    }

    pub(super) fn lowered_log_bytes() -> Option<u64> {
        LOG_BYTES.get()
    }

    /// The next `times` ledger syncs before a replay fail.
    pub(crate) fn fail_syncs(times: u32) {
        SYNC_FAILURES.set(times);
    }

    pub(super) fn sync_fails() -> bool {
        let left = SYNC_FAILURES.get();
        SYNC_FAILURES.set(left.saturating_sub(1));
        left > 0
    }

    pub(crate) fn inject(fault: Fault) {
        NEXT.set(Some(fault));
    }

    pub(super) fn on_write(file: &mut std::fs::File, line: &[u8]) -> Option<std::io::Error> {
        use std::io::Write as _;
        match NEXT.take()? {
            Fault::WriteFails { written } => {
                let _ = file.write_all(&line[..written.min(line.len())]);
                Some(std::io::Error::other("injected write failure"))
            }
            Fault::SyncFailsLineStays => {
                let _ = file.write_all(line);
                CUT_BACK_FAILS.set(true);
                Some(std::io::Error::other("injected sync failure"))
            }
        }
    }

    pub(super) fn cut_back_fails() -> bool {
        CUT_BACK_FAILS.take()
    }
}

/// A test-only interruption of an append: with `CF_PRESENT_TEST_CRASH_AT`
/// set to a byte count, the append writes that many bytes of its line,
/// syncs them and aborts the process, as a crash mid-write would.
#[cfg(test)]
mod crash {
    pub(super) const CRASH_AT: &str = "CF_PRESENT_TEST_CRASH_AT";

    pub(super) fn interrupt(file: &mut std::fs::File, line: &[u8]) {
        use std::io::Write as _;
        let Some(cut) = std::env::var(CRASH_AT)
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
        else {
            return;
        };
        let _ = file.write_all(&line[..cut.min(line.len())]);
        let _ = file.sync_data();
        std::process::abort();
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn r16_complete_invalid_ledger_record_refuses() {
        assert!(super::parse_ledger(std::path::Path::new("ledger"), b"{\n").is_err());
        let (events, kept) = super::parse_ledger(std::path::Path::new("ledger"), b"{").unwrap();
        assert!(events.is_empty());
        assert_eq!(kept, 0);
    }

    use super::*;

    /// The room each answer keeps holds the longest state line there is.
    #[test]
    fn a_state_line_fits_the_room_an_answer_keeps() {
        for event in [ResponseEvent::Delivered, ResponseEvent::Acknowledged] {
            let line = serde_json::to_vec(&event(StateRecord {
                sequence: u64::MAX,
                target: Uuid::max(),
                at_unix: u64::MAX,
            }))
            .unwrap();
            assert!((line.len() as u64) < STATE_LINE_BYTES, "{}", line.len());
        }
    }

    /// The largest record the bounds allow, with every part at its worst:
    /// question text of control characters (a six-byte escape each), the
    /// request's share as one string of its full size, `u64::MAX` numbers,
    /// the longest event and outcome names, and an amendment's `amends`.
    fn largest_record() -> ResponseEvent {
        use crate::form::{FieldKind, FieldSnapshot, OptionSnapshot};
        let text = |chars: usize| "\u{1}".repeat(chars);
        let fields = (0..limits::MAX_FORM_FIELDS)
            .map(|_| FieldSnapshot {
                id: "a".repeat(64),
                label: text(limits::MAX_FORM_LABEL_CHARS),
                kind: FieldKind::Choices,
                options: Some(
                    (0..limits::MAX_FIELD_OPTIONS)
                        .map(|_| OptionSnapshot {
                            value: text(limits::MAX_FORM_LABEL_CHARS),
                            label: text(limits::MAX_FORM_LABEL_CHARS),
                        })
                        .collect(),
                ),
            })
            .collect();
        ResponseEvent::Amendment(AnswerRecord {
            sequence: u64::MAX,
            answer_id: Uuid::max(),
            request_id: Uuid::max(),
            payload_digest: "f".repeat(64),
            session_id: Uuid::max(),
            revision: u64::MAX,
            form_id: "a".repeat(64),
            form_digest: "f".repeat(64),
            outcome: Outcome::Decline,
            values: Map::new(),
            rationales: BTreeMap::new(),
            reason: Some("x".repeat(limits::MAX_RECORD_REQUEST_BYTES)),
            question: QuestionSnapshot {
                title: text(limits::MAX_TITLE_BYTES),
                fields,
            },
            actor: Actor::Operator,
            created_at_unix: u64::MAX,
            amends: Some(Uuid::max()),
        })
    }

    /// The record cap is exactly the largest record's length, so every form
    /// the service accepts can be answered, and a cap one byte lower fails.
    #[test]
    fn the_answer_record_cap_is_the_largest_record() {
        let largest = serde_json::to_vec(&largest_record()).unwrap();
        let text_and_request = limits::MAX_SNAPSHOT_TEXT_BYTES + limits::MAX_RECORD_REQUEST_BYTES;
        assert_eq!(
            largest.len(),
            usize::try_from(limits::MAX_RESPONSE_RECORD_BYTES).unwrap(),
            "the record frame is {} bytes",
            largest.len() - text_and_request
        );
        let fit = limits::MAX_RESPONSE_LOG_BYTES / (limits::MAX_RESPONSE_RECORD_BYTES + 1);
        assert!(fit >= 34, "the ledger holds {fit} of the largest records");
    }

    #[test]
    fn a_torn_final_line_is_cut_and_a_middle_one_is_corruption() {
        let path = Path::new("responses.jsonl");
        let line = |sequence: u64| {
            let record = serde_json::json!({
                "event": "answer", "sequence": sequence, "answer_id": Uuid::from_u128(u128::from(sequence)),
                "request_id": Uuid::from_u128(100 + u128::from(sequence)), "payload_digest": "a".repeat(64),
                "session_id": Uuid::nil(), "revision": 1, "form_id": "f", "form_digest": "b".repeat(64),
                "outcome": "cancel", "values": {}, "rationales": {},
                "question": { "title": "T", "fields": [] }, "actor": "operator", "created_at_unix": 1
            });
            format!("{record}\n")
        };
        let whole = format!("{}{}", line(1), line(2));
        let (events, keep) = parse_ledger(path, whole.as_bytes()).unwrap();
        assert_eq!((events.len(), keep), (2, whole.len()));
        // No newline: torn, even though the bytes parse.
        let unterminated = whole.trim_end_matches('\n');
        let (events, keep) = parse_ledger(path, unterminated.as_bytes()).unwrap();
        assert_eq!((events.len(), keep), (1, line(1).len()));
        // A complete final record that does not parse is corruption.
        let broken = format!("{}{{\"event\":\"answ\n", line(1));
        assert!(parse_ledger(path, broken.as_bytes()).is_err());
        // A line that does not parse before the last: corruption.
        let middle = format!("{{\"event\":\"nonsense\"}}\n{}", line(1));
        assert!(matches!(
            parse_ledger(path, middle.as_bytes()),
            Err(PresentError::CorruptState(_))
        ));
        // Sequence, ids and amendments must hold together.
        let events = parse_ledger(path, whole.as_bytes()).unwrap().0;
        assert!(validate_ledger(path, &events, Uuid::nil()).is_ok());
        assert!(validate_ledger(path, &events, Uuid::from_u128(9)).is_err());
        assert!(validate_ledger(path, &events[1..], Uuid::nil()).is_err());
        let mut repeated = events.clone();
        if let ResponseEvent::Answer(record) = &mut repeated[1] {
            record.request_id = events[0].answer().unwrap().request_id;
        }
        assert!(validate_ledger(path, &repeated, Uuid::nil()).is_err());
        let mut amending = events.clone();
        if let ResponseEvent::Answer(record) = &mut amending[1] {
            record.amends = Some(events[0].answer().unwrap().answer_id);
        }
        assert!(
            validate_ledger(path, &amending, Uuid::nil()).is_err(),
            "an answer line cannot amend"
        );
        let ResponseEvent::Answer(record) = amending[1].clone() else {
            unreachable!()
        };
        amending[1] = ResponseEvent::Amendment(record);
        assert!(validate_ledger(path, &amending, Uuid::nil()).is_ok());
        if let ResponseEvent::Amendment(record) = &mut amending[1] {
            record.form_id = "g".to_string();
        }
        assert!(
            validate_ledger(path, &amending, Uuid::nil()).is_err(),
            "an amendment names an answer of its own form"
        );
    }

    /// TSK-120: a `delivered` line follows the answer it names, once; an
    /// `acknowledged` line follows the delivery of an answer, once. An
    /// acknowledgment of an id that is no answer names a review.
    #[test]
    fn delivery_lines_hold_together_with_their_answers() {
        let path = Path::new("responses.jsonl");
        let answer = Uuid::from_u128(1);
        let answer_line = serde_json::json!({
            "event": "answer", "sequence": 1, "answer_id": answer,
            "request_id": Uuid::from_u128(101), "payload_digest": "a".repeat(64),
            "session_id": Uuid::nil(), "revision": 1, "form_id": "f", "form_digest": "b".repeat(64),
            "outcome": "cancel", "values": {}, "rationales": {},
            "question": { "title": "T", "fields": [] }, "actor": "operator", "created_at_unix": 1
        });
        let state = |event: &str, sequence: u64, target: Uuid| {
            serde_json::json!({
                "event": event, "sequence": sequence, "target": target, "at_unix": 2
            })
        };
        let check = |lines: &[serde_json::Value]| {
            let mut text = String::new();
            for line in lines {
                text.push_str(&line.to_string());
                text.push('\n');
            }
            let (events, _) = parse_ledger(path, text.as_bytes()).unwrap();
            assert_eq!(events.len(), lines.len(), "every line parses");
            validate_ledger(path, &events, Uuid::nil())
        };
        let review = Uuid::from_u128(7);
        let delivered = state("delivered", 2, answer);
        assert!(check(&[answer_line.clone(), delivered.clone()]).is_ok());
        assert!(check(&[
            answer_line.clone(),
            delivered.clone(),
            state("acknowledged", 3, answer),
            state("acknowledged", 4, review),
        ])
        .is_ok());
        for broken in [
            vec![state("delivered", 1, answer), answer_line.clone()],
            vec![answer_line.clone(), state("delivered", 2, review)],
            vec![
                answer_line.clone(),
                delivered.clone(),
                state("delivered", 3, answer),
            ],
            vec![answer_line.clone(), state("acknowledged", 2, answer)],
            vec![
                answer_line.clone(),
                delivered.clone(),
                state("acknowledged", 3, answer),
                state("acknowledged", 4, answer),
            ],
            vec![answer_line.clone(), state("delivered", 3, answer)],
        ] {
            assert!(check(&broken).is_err(), "{broken:?}");
        }
    }

    /// AC-5: an append interrupted by a crash leaves the ledger whole or
    /// without the line. The test re-runs its own binary as a child that
    /// writes part of the line through the test-only hook, syncs it and
    /// aborts; the parent then reopens the store.
    #[test]
    fn a_crash_mid_append_leaves_the_ledger_whole_or_without_the_line() {
        use crate::answer_contract_tests::FormsSession;

        if std::env::var_os(CHILD_ROOT).is_some() {
            return;
        }
        let session = FormsSession::open();
        let first = crate::contract_tests::fixture_json("answers/submit-valid.json");
        let stored = session.submit(&session.body(&first, &[])).unwrap();
        // A correction: one form holds one original answer.
        let mut second = first.clone();
        second["request_id"] = serde_json::json!(Uuid::from_u128(0x00c0_ffee));
        second["values"]["keep-days"] = serde_json::json!(90);
        let correct = |request: &serde_json::Value, original: Uuid| {
            let mut request = request.clone();
            request["amends"] = serde_json::json!(original);
            request
        };
        let body = session.body(&correct(&second, stored.answer_id), &[]);
        let body_path = session.store.root().with_file_name("crash-body.json");
        std::fs::write(&body_path, &body).unwrap();
        let before = session.ledger_bytes().unwrap();
        let line_len = {
            // The line the child writes has the length of an equal record.
            let probe = FormsSession::open();
            let original = probe.submit(&probe.body(&first, &[])).unwrap().answer_id;
            probe
                .submit(&probe.body(&correct(&second, original), &[]))
                .unwrap();
            let bytes = probe.ledger_bytes().unwrap();
            bytes.len() - (bytes.iter().position(|byte| *byte == b'\n').unwrap() + 1)
        };
        for cut in [1, line_len / 2, line_len - 1, line_len] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "responses::tests::crash_child",
                    "--test-threads=1",
                    "--nocapture",
                ])
                .env(crash::CRASH_AT, cut.to_string())
                .env(CHILD_ROOT, session.store.root())
                .env(CHILD_SESSION, session.id.to_string())
                .env(CHILD_BODY, &body_path)
                .output()
                .unwrap();
            assert!(
                !output.status.success(),
                "cut {cut}: the child must abort: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let events = session.store.responses(session.id).unwrap();
            let after = session.ledger_bytes().unwrap();
            if cut == line_len {
                // The whole line and its newline reached the disk before
                // the crash: it stays, and the retry gets its receipt.
                assert_eq!(events.len(), 2, "cut {cut}");
                assert_eq!(after.len(), before.len() + line_len);
                let retry = session.submit(&body).unwrap();
                assert!(retry.replayed && retry.sequence == 2, "cut {cut}");
            } else {
                assert_eq!(events.len(), 1, "cut {cut}: the torn line is cut");
                assert_eq!(after, before, "cut {cut}");
                assert_eq!(events[0].answer().unwrap().answer_id, stored.answer_id);
            }
        }
        // The session still works: the interrupted request stores on retry
        // when it was cut, and the next answer takes the next sequence.
        let mut third = first.clone();
        third["request_id"] = serde_json::json!(Uuid::from_u128(0x00c0_ffef));
        let receipt = session
            .submit(&session.body(&correct(&third, stored.answer_id), &[]))
            .unwrap();
        assert_eq!((receipt.sequence, receipt.replayed), (3, false));
        assert_eq!(session.store.responses(session.id).unwrap().len(), 3);
    }

    const CHILD_ROOT: &str = "CF_PRESENT_TEST_CRASH_ROOT";
    const CHILD_SESSION: &str = "CF_PRESENT_TEST_CRASH_SESSION";
    const CHILD_BODY: &str = "CF_PRESENT_TEST_CRASH_BODY";

    /// The crash child: does nothing in a normal run.
    #[test]
    fn crash_child() {
        let (Some(root), Some(session), Some(body)) = (
            std::env::var_os(CHILD_ROOT),
            std::env::var(CHILD_SESSION).ok(),
            std::env::var_os(CHILD_BODY),
        ) else {
            return;
        };
        let store = SessionStore::at_root(PathBuf::from(root), "key".to_string()).unwrap();
        let body = std::fs::read(body).unwrap();
        let result = store.submit_answer(session.parse().unwrap(), &body);
        // The hook aborts before this; reaching it fails the parent's check.
        eprintln!("crash child returned: {result:?}");
        std::process::exit(0);
    }

    /// AC-3: a deterministic generator drives sequences of new answers,
    /// retries, reused request ids, amendments, invalid bodies and document
    /// updates against one session, and checks the ledger and every receipt
    /// against a model after each step.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn generated_submission_sequences_keep_the_ledger_consistent() {
        use crate::answer_contract_tests::FormsSession;
        use crate::document::{parse_document, ParsedDocument};

        struct Sent {
            body: Vec<u8>,
            receipt: AnswerReceipt,
            amendment: bool,
            form: &'static str,
        }
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let forms_json = crate::contract_tests::fixture_bytes("documents/v2-forms.json");
        for run in 0_u8..24 {
            let session = FormsSession::open();
            let mut revision = 1_u64;
            let mut sent: Vec<Sent> = Vec::new();
            let mut request_counter = 0_u128;
            for step in 0..40 {
                let context = format!("run {run} step {step}");
                let before = session.ledger_bytes();
                let digest_of = |form: &str| {
                    let crate::state::RevisionContent::Supported { document } =
                        session.store.current_revision(session.id).unwrap().content
                    else {
                        unreachable!()
                    };
                    crate::state::block_digest(
                        document
                            .walk()
                            .into_iter()
                            .find(|b| b.id() == form)
                            .unwrap(),
                    )
                };
                let mut fresh = || {
                    request_counter += 1;
                    Uuid::from_u128((u128::from(run) << 64) | request_counter)
                };
                let valid =
                    |form: &'static str, request_id: Uuid, amends: Option<Uuid>, pick: u64| {
                        let index = usize::try_from(pick % 2).unwrap();
                        let (home, choice) = (["local", "repo"][index], ["a", "b"][index]);
                        let mut request = if form == "store-choice" {
                            serde_json::json!({
                                "values": {
                                    "home": home,
                                    "keep-days": 1 + pick % 365,
                                },
                                "rationales": { "home": format!("because {pick}") },
                            })
                        } else {
                            serde_json::json!({
                                "values": { "choice": choice },
                                "rationales": {},
                            })
                        };
                        request["request_id"] = serde_json::json!(request_id);
                        request["session_id"] = serde_json::json!(session.id);
                        request["revision"] = serde_json::json!(revision);
                        request["form_id"] = serde_json::json!(form);
                        request["form_digest"] = serde_json::json!(digest_of(form));
                        request["outcome"] = serde_json::json!("submit");
                        if let Some(amends) = amends {
                            request["amends"] = serde_json::json!(amends);
                        }
                        serde_json::to_vec(&request).unwrap()
                    };
                let form: &'static str = if next(2) == 0 {
                    "store-choice"
                } else {
                    "d-scope"
                };
                // The form's original answer and its latest answer or
                // correction: the one digest never changes here, so a form
                // holds at most one original.
                let original = sent
                    .iter()
                    .find(|earlier| earlier.form == form && !earlier.amendment)
                    .map(|earlier| earlier.receipt.answer_id);
                let latest = sent
                    .iter()
                    .rev()
                    .find(|earlier| earlier.form == form)
                    .map(|earlier| earlier.receipt.answer_id);
                match next(7) {
                    // A new answer: stored, or refused when the form has one.
                    0 | 1 => {
                        let body = valid(form, fresh(), None, next(1000));
                        let result = session.submit(&body);
                        if let Some(original) = original {
                            match result {
                                Err(PresentError::Review {
                                    code: "answer_exists",
                                    details,
                                    ..
                                }) => assert_eq!(
                                    details,
                                    serde_json::json!({
                                        "answer_id": original,
                                        "latest_answer_id": latest,
                                        "state": "stored",
                                    }),
                                    "{context}"
                                ),
                                other => panic!("{context}: {other:?}"),
                            }
                            assert_eq!(session.ledger_bytes(), before, "{context}");
                        } else {
                            let receipt = result.unwrap();
                            assert_eq!(receipt.sequence, sent.len() as u64 + 1, "{context}");
                            assert!(!receipt.replayed, "{context}");
                            sent.push(Sent {
                                body,
                                receipt,
                                amendment: false,
                                form,
                            });
                        }
                    }
                    // A retry of an earlier request, even after an update.
                    2 if !sent.is_empty() => {
                        let earlier = &sent[usize::try_from(next(sent.len() as u64)).unwrap()];
                        let receipt = session.submit(&earlier.body).unwrap();
                        assert!(receipt.replayed, "{context}");
                        assert_eq!(
                            AnswerReceipt {
                                replayed: false,
                                ..receipt
                            },
                            earlier.receipt,
                            "{context}"
                        );
                        assert_eq!(session.ledger_bytes(), before, "{context}");
                    }
                    // An earlier request id with a different payload.
                    3 if !sent.is_empty() => {
                        let earlier = &sent[usize::try_from(next(sent.len() as u64)).unwrap()];
                        let mut changed: Value = serde_json::from_slice(&earlier.body).unwrap();
                        changed["rationales"] = serde_json::json!({});
                        changed["values"] = serde_json::json!({});
                        changed["outcome"] = serde_json::json!("cancel");
                        let body = serde_json::to_vec(&changed).unwrap();
                        let result = session.store.submit_answer(session.id, &body);
                        assert!(
                            matches!(
                                result,
                                Err(PresentError::Review {
                                    code: "request_id_conflict",
                                    ..
                                })
                            ),
                            "{context}: {result:?}"
                        );
                        assert_eq!(session.ledger_bytes(), before, "{context}");
                    }
                    // An amendment: of an original answer of the same form it
                    // stores; of an amendment or another form's answer it is
                    // refused.
                    4 if !sent.is_empty() => {
                        let target = &sent[usize::try_from(next(sent.len() as u64)).unwrap()];
                        let (target_id, target_form, target_is_amendment) =
                            (target.receipt.answer_id, target.form, target.amendment);
                        let body = valid(form, fresh(), Some(target_id), next(1000));
                        let result = session.submit(&body);
                        if target_is_amendment || target_form != form {
                            assert!(
                                matches!(
                                    result,
                                    Err(PresentError::Review {
                                        code: "invalid_amendment",
                                        ..
                                    })
                                ),
                                "{context}: {result:?}"
                            );
                            assert_eq!(session.ledger_bytes(), before, "{context}");
                        } else {
                            let receipt = result.unwrap();
                            assert_eq!(receipt.sequence, sent.len() as u64 + 1, "{context}");
                            sent.push(Sent {
                                body,
                                receipt,
                                amendment: true,
                                form,
                            });
                        }
                    }
                    // An invalid body: a value out of range, or the old
                    // revision after an update.
                    5 => {
                        let mut body: Value =
                            serde_json::from_slice(&valid(form, fresh(), None, next(1000)))
                                .unwrap();
                        let stale = revision > 1 && next(2) == 0;
                        if stale {
                            body["revision"] = serde_json::json!(revision - 1);
                        } else if form == "store-choice" {
                            body["values"]["keep-days"] = serde_json::json!(366 + next(10));
                        } else {
                            body["values"]["choice"] = serde_json::json!("z");
                        }
                        let result = session.submit(&serde_json::to_vec(&body).unwrap());
                        let expected = if stale {
                            "stale_revision"
                        } else if original.is_some() {
                            "answer_exists"
                        } else {
                            "invalid_answer"
                        };
                        assert!(
                            matches!(&result, Err(PresentError::Review { code, .. }) if *code == expected),
                            "{context}: {result:?}"
                        );
                        assert_eq!(session.ledger_bytes(), before, "{context}");
                    }
                    // A new revision of the same document.
                    _ => {
                        let ParsedDocument::Supported(document) =
                            parse_document(&forms_json).unwrap()
                        else {
                            unreachable!()
                        };
                        revision = session
                            .store
                            .update_document(session.id, ParsedDocument::Supported(document))
                            .unwrap();
                    }
                }
                // The ledger matches the model after every step.
                let events = session.store.responses(session.id).unwrap();
                assert_eq!(events.len(), sent.len(), "{context}");
                for (event, model) in events.iter().zip(&sent) {
                    let record = event.answer().unwrap();
                    assert_eq!(record.answer_id, model.receipt.answer_id, "{context}");
                    assert_eq!(record.sequence, model.receipt.sequence, "{context}");
                    assert_eq!(
                        record.payload_digest,
                        crate::form::sha256_hex(&model.body),
                        "{context}"
                    );
                    assert_eq!(
                        matches!(event, ResponseEvent::Amendment(_)),
                        model.amendment
                    );
                }
                if let Some(bytes) = session.ledger_bytes() {
                    assert!(bytes.ends_with(b"\n"), "{context}");
                }
            }
        }
    }
}
