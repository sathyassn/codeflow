//! The goal record `project-management/goal.md`: parse it, check it, and
//! build the view that `codeflow goal show` and the board export print.
//!
//! The record holds what a person decides. It has no state and no approval:
//! the states come from `state::proof_state`, and who approved a version is
//! read from the merge on `main` that brought it. A change takes effect
//! when a person merges it into `main`; until then the view shows the
//! version on `main` and names the proposed change in one line.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use git2::{Oid, Repository};
use serde::Serialize;

use super::doc::{
    ApprovalKind, ConditionView, CountReading, CountTrust, CountView, DecisionView, DeliveryView,
    DueMoveView, DueView, Fact, GoalApproval, GoalView, ProofView, Visibility,
};
use super::model::{
    Count, CountFile, CountSource, Decision, Delivery, GoalError, GoalErrorKey, GoalRecord, Proof,
    Reason, ReasonKey, WorkId, COUNT_MAX_AGE_HOURS,
};
use super::state::{self, Facts};
use crate::workgraph::history;

/// Where the record lives, relative to the repository root.
pub const GOAL_PATH: &str = "project-management/goal.md";

/// Keys that would hold a typed state or a typed approval. A record that
/// has one anywhere is refused with `typed_state`.
const STATE_KEYS: &[&str] = &[
    "state",
    "status",
    "done",
    "finished",
    "complete",
    "completed",
    "progress",
    "result",
    "approved",
    "approved_by",
    "approved_at",
    "version",
];

/// Record keys that would say a second time what the goal record says
/// about a delivery.
const DELIVERY_KEYS: &[&str] = &["priority", "target_date", "due", "due_date"];

fn error(key: GoalErrorKey, place: impl Into<String>, detail: impl Into<String>) -> GoalError {
    GoalError {
        key,
        place: place.into(),
        detail: detail.into(),
    }
}

fn reason(key: ReasonKey, detail: impl Into<String>) -> Reason {
    Reason {
        key,
        detail: detail.into(),
    }
}

// ---------------------------------------------------------------------------
// Parse
// ---------------------------------------------------------------------------

/// Split the front matter from the file text. Windows line ends read as
/// Unix line ends; a leading byte order mark is dropped.
///
/// # Errors
/// Refuses an empty file, a file without front matter, and text below it.
pub fn front_matter(text: &str) -> Result<String, GoalError> {
    let text = text
        .strip_prefix('\u{FEFF}')
        .unwrap_or(text)
        .replace("\r\n", "\n");
    if text.trim().is_empty() {
        return Err(error(
            GoalErrorKey::EmptyRecord,
            "record",
            "the goal record is empty",
        ));
    }
    if text.contains('\r') {
        return Err(error(
            GoalErrorKey::Parse,
            "record",
            "the goal record has a carriage return that does not end a line",
        ));
    }
    let Some(rest) = text.strip_prefix("---\n") else {
        return Err(error(
            GoalErrorKey::Parse,
            "record",
            "the goal record must start with a line of three hyphens (---)",
        ));
    };
    let (yaml, after) = if let Some(after) = rest.strip_prefix("---\n") {
        ("", after)
    } else if rest == "---" {
        ("", "")
    } else if let Some(index) = rest.find("\n---\n") {
        (&rest[..=index], &rest[index + 5..])
    } else if let Some(yaml) = rest.strip_suffix("\n---") {
        (yaml, "")
    } else {
        return Err(error(
            GoalErrorKey::Parse,
            "record",
            "the front matter has no closing line of three hyphens (---)",
        ));
    };
    if !after.trim().is_empty() {
        return Err(error(
            GoalErrorKey::TextAfterFrontMatter,
            "record",
            "the goal record holds only front matter; put notes in the pull request",
        ));
    }
    if yaml
        .lines()
        .all(|line| line.trim().is_empty() || line.trim_start().starts_with('#'))
    {
        return Err(error(
            GoalErrorKey::EmptyRecord,
            "record",
            "the front matter has no keys",
        ));
    }
    Ok(yaml.to_string())
}

fn walk_keys(value: &serde_yaml::Value, path: &str, typed: &mut Vec<GoalError>) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (key, inner) in map {
                let name = key.as_str().unwrap_or_default();
                let here = if path.is_empty() {
                    name.to_string()
                } else {
                    format!("{path}.{name}")
                };
                if name.to_ascii_lowercase().starts_with("device") {
                    typed.push(error(
                        GoalErrorKey::BadDecision,
                        here.clone(),
                        "a goal record names no device: the repository can be public",
                    ));
                }
                if STATE_KEYS.contains(&name.to_ascii_lowercase().as_str()) {
                    typed.push(error(
                        GoalErrorKey::TypedState,
                        here.clone(),
                        "a goal record holds no state and no approval; CodeFlow calculates states and reads the approval from the merge on main",
                    ));
                }
                walk_keys(inner, &here, typed);
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for (index, inner) in items.iter().enumerate() {
                let id = inner
                    .get("id")
                    .and_then(serde_yaml::Value::as_str)
                    .map_or_else(|| index.to_string(), str::to_string);
                walk_keys(inner, &format!("{path}[{id}]"), typed);
            }
        }
        serde_yaml::Value::Tagged(tagged) => walk_keys(&tagged.value, path, typed),
        _ => {}
    }
}

/// Proof items and dates, checked on the YAML before the typed read, so
/// each gets its own key instead of a general parse error.
fn items_and_dates(value: &serde_yaml::Value, found: &mut Vec<GoalError>) {
    let place_of = |list: &str, item: &serde_yaml::Value, index: usize| {
        let id = item
            .get("id")
            .and_then(serde_yaml::Value::as_str)
            .map_or_else(|| index.to_string(), str::to_string);
        format!("{list}[{id}]")
    };
    for list in ["finished_when", "deliveries"] {
        let Some(items) = value.get(list).and_then(serde_yaml::Value::as_sequence) else {
            continue;
        };
        for (index, item) in items.iter().enumerate() {
            let place = place_of(list, item, index);
            for text in strings(item.get("proven_by")) {
                if let Err(detail) = Proof::parse(&text) {
                    found.push(error(GoalErrorKey::BadProof, &place, detail));
                }
            }
            for text in strings(item.get("scope")) {
                if let Err(detail) = WorkId::parse(&text) {
                    found.push(error(
                        GoalErrorKey::BadProof,
                        &place,
                        format!("scope item {detail}"),
                    ));
                }
            }
            let Some(due) = item.get("due") else { continue };
            if let Some(first) = due.get("first").and_then(serde_yaml::Value::as_str) {
                if let Err(detail) = check_date(first) {
                    found.push(error(
                        GoalErrorKey::BadDate,
                        &place,
                        format!("first due date {detail}"),
                    ));
                }
            }
            for (number, step) in due
                .get("moves")
                .and_then(serde_yaml::Value::as_sequence)
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let Some(to) = step.get("to").and_then(serde_yaml::Value::as_str) {
                    if let Err(detail) = check_date(to) {
                        found.push(error(
                            GoalErrorKey::BadDate,
                            &place,
                            format!("move {} {detail}", number + 1),
                        ));
                    }
                }
                let reason = step
                    .get("reason")
                    .and_then(serde_yaml::Value::as_str)
                    .unwrap_or_default();
                if reason.trim().is_empty() {
                    found.push(error(
                        GoalErrorKey::MoveWithoutReason,
                        &place,
                        format!("move {} of the due date has no reason", number + 1),
                    ));
                }
            }
        }
    }
}

fn strings(value: Option<&serde_yaml::Value>) -> Vec<String> {
    value
        .and_then(serde_yaml::Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

/// A `YYYY-MM-DD` date that exists.
fn check_date(text: &str) -> Result<(), String> {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
    if !shaped {
        return Err(format!("{text:?} is not a date in the form YYYY-MM-DD"));
    }
    let year: u32 = text[0..4].parse().unwrap_or(0);
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return Err(format!("{text:?} has no month {month}")),
    };
    if day == 0 || day > last {
        return Err(format!("{text:?} has no day {day} in its month"));
    }
    Ok(())
}

/// Parse a goal record from its file text.
///
/// Refusals come in a fixed order, so the reader gets the most specific
/// message: empty or misshaped file, YAML that does not parse (a key
/// written twice included), a typed state or a device key, a bad proof or
/// date, then an
/// unknown key or a wrong type.
///
/// # Errors
/// Every refusal found at the first stage that fails.
pub fn parse(text: &str) -> Result<GoalRecord, Vec<GoalError>> {
    let yaml = front_matter(text).map_err(|refusal| vec![refusal])?;
    let value: serde_yaml::Value = serde_yaml::from_str(&yaml).map_err(|failure| {
        vec![error(
            GoalErrorKey::Parse,
            "record",
            // The parser's own message can quote a value of the record.
            failure.location().map_or_else(
                || "the front matter is not valid YAML".to_string(),
                |at| {
                    format!(
                        "the front matter is not valid YAML at line {}, column {}",
                        at.line(),
                        at.column()
                    )
                },
            ),
        )]
    })?;
    if !value.is_mapping() {
        return Err(vec![error(
            GoalErrorKey::Parse,
            "record",
            "the front matter is not a mapping of keys",
        )]);
    }
    let mut found = Vec::new();
    walk_keys(&value, "", &mut found);
    if !found.is_empty() {
        return Err(found);
    }
    items_and_dates(&value, &mut found);
    if !found.is_empty() {
        return Err(found);
    }
    serde_yaml::from_value::<GoalRecord>(value).map_err(|failure| {
        let text = failure.to_string();
        let key = if text.contains("unknown field") {
            GoalErrorKey::UnknownField
        } else {
            GoalErrorKey::Parse
        };
        // Fixed words: the parser's message can quote a value.
        vec![error(
            key,
            "record",
            if key == GoalErrorKey::UnknownField {
                "the goal record has a field its form does not know"
            } else {
                "the goal record does not have its form"
            },
        )]
    })
}

// ---------------------------------------------------------------------------
// Check
// ---------------------------------------------------------------------------

/// What the check needs from one task or epic record.
#[derive(Debug, Clone, Default)]
pub struct RecordFacts {
    pub epic: Option<String>,
    /// The keys among `priority`, `target_date`, `due` and `due_date` that
    /// the record carries with a value.
    pub delivery_keys: Vec<String>,
}

/// The task and epic records of a repository, by id.
#[derive(Debug, Clone, Default)]
pub struct Records {
    pub tasks: BTreeMap<String, RecordFacts>,
    pub epics: BTreeMap<String, RecordFacts>,
    /// Records that did not parse, as `path: error`.
    pub damaged: Vec<String>,
}

impl Records {
    /// Read the task and epic records under `<root>/project-management`.
    ///
    /// # Errors
    /// Returns why the record folders cannot be listed.
    pub fn read(root: &Path) -> Result<Self, String> {
        let pm = root.join("project-management");
        let mut records = Self::default();
        let tasks = crate::workgraph::layout::task_record_files(&pm)
            .map_err(|failure| format!("cannot list the task records: {failure}"))?;
        let epics = crate::workgraph::layout::epic_record_files(&pm)
            .map_err(|failure| format!("cannot list the epic records: {failure}"))?;
        for (files, is_task) in [(tasks, true), (epics, false)] {
            for path in files {
                // A name that is not UTF-8 is named as damaged and never
                // read through a decoded name, which could be another file.
                let shown = match super::checkout_relative(root, &path) {
                    Ok(shown) => shown,
                    Err(shown) => {
                        records
                            .damaged
                            .push(format!("{shown}: {}", super::NAME_NOT_UTF8));
                        continue;
                    }
                };
                // Fixed words: an I/O message can hold a path outside the
                // repository.
                let bytes = super::read_in_checkout(root, &shown).map_err(|failure| {
                    super::export::fixed_read_reason(&failure.to_string(), failure.kind())
                });
                records.add(&shown, bytes, is_task);
            }
        }
        Ok(records)
    }

    /// The records from texts already read, such as the records at a
    /// commit of `main` (`board export --at`). An `Err` text is damaged.
    #[must_use]
    pub fn from_texts(
        tasks: &[(String, Result<String, String>)],
        epics: &[(String, Result<String, String>)],
    ) -> Self {
        let mut records = Self::default();
        for (texts, is_task) in [(tasks, true), (epics, false)] {
            for (path, text) in texts {
                let bytes = text.clone().map(String::into_bytes);
                records.add(path, bytes, is_task);
            }
        }
        records
    }

    fn add(&mut self, shown: &str, bytes: Result<Vec<u8>, String>, is_task: bool) {
        let parsed = bytes.and_then(|bytes| {
            // Fixed words: the parser's message can quote a value.
            crate::validate::parse_frontmatter_map(&bytes)
                .map_err(|_| "the front matter is missing or is not a valid record".to_string())
        });
        let map = match parsed {
            Ok(map) => map,
            Err(failure) => {
                self.damaged.push(format!("{shown}: {failure}"));
                return;
            }
        };
        let Some(id) = map.get("id").and_then(serde_yaml::Value::as_str) else {
            self.damaged.push(format!("{shown}: the record has no id"));
            return;
        };
        let facts = RecordFacts {
            epic: map
                .get("epic_id")
                .and_then(serde_yaml::Value::as_str)
                .map(str::to_string),
            delivery_keys: DELIVERY_KEYS
                .iter()
                .filter(|key| map.get(**key).is_some_and(|value| !value.is_null()))
                .map(|key| (*key).to_string())
                .collect(),
        };
        let target = if is_task {
            &mut self.tasks
        } else {
            &mut self.epics
        };
        target.insert(id.to_string(), facts);
    }

    fn get(&self, work: &WorkId) -> Option<&RecordFacts> {
        match work {
            WorkId::Task(id) => self.tasks.get(id),
            WorkId::Epic(id) => self.epics.get(id),
        }
    }
}

/// A condition or delivery id: lowercase letters, digits, dots and
/// hyphens, starting with a letter or digit, at most 40 characters.
fn is_local_id(text: &str) -> bool {
    (1..=40).contains(&text.len())
        && text
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && text.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.' || byte == b'-'
        })
}

/// A relative path inside the repository: `/` separators, no empty, `.` or
/// `..` part, no leading `/`, no backslash or drive letter.
fn is_repository_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// An event reference `<source>:<item>/<event>`: the source is lowercase
/// letters, digits, dots, hyphens and underscores; item and event are
/// letters, digits, dots, hyphens and underscores; nothing else.
fn is_event_ref(text: &str) -> bool {
    let part = |piece: &str, lower: bool| {
        !piece.is_empty()
            && piece.len() <= 80
            && piece.bytes().all(|byte| {
                (if lower {
                    byte.is_ascii_lowercase()
                } else {
                    byte.is_ascii_alphabetic()
                }) || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'-' | b'_')
            })
    };
    let Some((source, rest)) = text.split_once(':') else {
        return false;
    };
    let Some((item, event)) = rest.split_once('/') else {
        return false;
    };
    part(source, true) && part(item, false) && part(event, false)
}

fn decision_problems(record: &GoalRecord, found: &mut Vec<GoalError>) {
    let Some(decision) = &record.decision else {
        return;
    };
    for (field, value) in [
        ("question_event", &decision.question_event),
        ("answer_event", &decision.answer_event),
    ] {
        if !is_event_ref(value) {
            found.push(error(
                GoalErrorKey::BadDecision,
                format!("decision.{field}"),
                format!("{value:?} is not in the form <source>:<item>/<event>"),
            ));
        }
    }
    if decision.question_event == decision.answer_event {
        found.push(error(
            GoalErrorKey::BadDecision,
            "decision",
            "the question event and the answer event are the same",
        ));
    }
    if utc_seconds(&decision.answered_at).is_none() {
        found.push(error(
            GoalErrorKey::BadDecision,
            "decision.answered_at",
            format!(
                "{:?} is not a UTC time in the form YYYY-MM-DDTHH:MM:SSZ",
                decision.answered_at
            ),
        ));
    }
}

/// The checks that need only the record.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn problems<'a>(record: &'a GoalRecord) -> Vec<GoalError> {
    let mut found = Vec::new();
    decision_problems(record, &mut found);
    if record.statement.trim().is_empty() {
        found.push(error(
            GoalErrorKey::EmptyText,
            "statement",
            "the goal statement is empty",
        ));
    }
    if record.deliveries.is_empty() {
        found.push(error(
            GoalErrorKey::EmptyScope,
            "deliveries",
            "the goal record names no delivery",
        ));
    }
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    let mut check_id = |id: &'a str, kind: &str, place: &str, found: &mut Vec<GoalError>| {
        if !is_local_id(id) {
            found.push(error(
                GoalErrorKey::EmptyText,
                place,
                format!("the {kind} id {id:?} must be 1 to 40 lowercase letters, digits, dots and hyphens"),
            ));
        }
        if !ids.insert(id) {
            found.push(error(
                GoalErrorKey::DuplicateId,
                place,
                format!("the id {id:?} is used twice"),
            ));
        }
    };
    for condition in &record.finished_when {
        let place = format!("finished_when[{}]", condition.id);
        check_id(&condition.id, "condition", &place, &mut found);
        if condition.text.trim().is_empty() {
            found.push(error(
                GoalErrorKey::EmptyText,
                &place,
                "the condition has no text",
            ));
        }
    }
    let mut owner: BTreeMap<&WorkId, &str> = BTreeMap::new();
    for delivery in &record.deliveries {
        let place = format!("deliveries[{}]", delivery.id);
        check_id(&delivery.id, "delivery", &place, &mut found);
        if delivery.outcome.trim().is_empty() {
            found.push(error(
                GoalErrorKey::EmptyText,
                &place,
                "the delivery has no outcome",
            ));
        }
        if delivery.scope.is_empty() && delivery.proven_by.is_empty() && !delivery.standing {
            found.push(error(
                GoalErrorKey::EmptyScope,
                &place,
                "the delivery names no task, no epic and no proof; ongoing work without an end is marked standing: true",
            ));
        }
        let mut count_names = BTreeSet::new();
        for count in &delivery.counts {
            let what = format!("count {:?}", count.name);
            if !is_local_id(&count.name) {
                found.push(error(
                    GoalErrorKey::BadCount,
                    &place,
                    format!(
                        "{what}: a name is 1 to 40 lowercase letters, digits, dots and hyphens"
                    ),
                ));
            }
            if !count_names.insert(count.name.as_str()) {
                found.push(error(
                    GoalErrorKey::BadCount,
                    &place,
                    format!("{what} is named twice in this delivery"),
                ));
            }
            if !is_repository_path(&count.file) {
                found.push(error(
                    GoalErrorKey::BadCount,
                    &place,
                    format!("{what}: file {:?} must be a relative path inside the repository, with / and without ..", count.file),
                ));
            }
            if count
                .max_age_hours
                .is_some_and(|hours| !(1..=8760).contains(&hours))
            {
                found.push(error(
                    GoalErrorKey::BadCount,
                    &place,
                    format!("{what}: max_age_hours is 1 to 8760"),
                ));
            }
        }
        if delivery.standing && delivery.due.is_some() {
            found.push(error(
                GoalErrorKey::StandingWithDue,
                &place,
                "a standing delivery has no end, so it has no due date",
            ));
        }
        for work in &delivery.scope {
            if let Some(other) = owner.insert(work, delivery.id.as_str()) {
                let detail = if other == delivery.id {
                    format!("{work} is listed twice in this delivery")
                } else {
                    format!("{work} belongs to delivery {other} and to delivery {}; a task or epic belongs to one delivery", delivery.id)
                };
                found.push(error(GoalErrorKey::DuplicateScope, &place, detail));
            }
        }
        if let Some(due) = &delivery.due {
            let mut before = due.first.as_str();
            for (index, step) in due.moves.iter().enumerate() {
                if step.to == before {
                    found.push(error(
                        GoalErrorKey::BadDate,
                        &place,
                        format!(
                            "move {} keeps the due date at {before}; a move changes the date",
                            index + 1
                        ),
                    ));
                }
                before = &step.to;
            }
        }
    }
    found
}

/// Checks against the task and epic records: every named record exists,
/// no task is in two deliveries through its epic, and no scope record says
/// again what the goal record says about its delivery.
#[must_use]
pub fn against_records(record: &GoalRecord, records: &Records) -> Vec<GoalError> {
    let mut found = Vec::new();
    let mut epic_owner: BTreeMap<&str, &str> = BTreeMap::new();
    for delivery in &record.deliveries {
        for work in &delivery.scope {
            if let WorkId::Epic(id) = work {
                epic_owner.insert(id, &delivery.id);
            }
        }
    }
    for delivery in &record.deliveries {
        let place = format!("deliveries[{}]", delivery.id);
        for work in &delivery.scope {
            let Some(facts) = records.get(work) else {
                found.push(error(
                    GoalErrorKey::NoRecord,
                    &place,
                    format!("{work} has no record in project-management"),
                ));
                continue;
            };
            for key in &facts.delivery_keys {
                found.push(error(
                    GoalErrorKey::SaidTwice,
                    &place,
                    format!("{work} carries {key} in its own record, and the goal record sets it for delivery {}; remove it from {work}", delivery.id),
                ));
            }
            if let (WorkId::Task(id), Some(epic)) = (work, facts.epic.as_deref()) {
                if let Some(other) = epic_owner.get(epic).filter(|other| **other != delivery.id) {
                    found.push(error(
                        GoalErrorKey::TaskInTwoDeliveries,
                        &place,
                        format!(
                            "{id} is in this delivery, and its epic {epic} is in delivery {other}"
                        ),
                    ));
                }
            }
        }
    }
    let proofs = record
        .finished_when
        .iter()
        .map(|condition| {
            (
                format!("finished_when[{}]", condition.id),
                &condition.proven_by,
            )
        })
        .chain(
            record
                .deliveries
                .iter()
                .map(|delivery| (format!("deliveries[{}]", delivery.id), &delivery.proven_by)),
        );
    for (place, items) in proofs {
        for proof in items {
            let work = match proof {
                Proof::Work(work) => work.clone(),
                Proof::Merge(task) => WorkId::Task(task.clone()),
                Proof::Test(_) | Proof::Release(_) => continue,
            };
            if records.get(&work).is_none() {
                found.push(error(
                    GoalErrorKey::NoRecord,
                    &place,
                    format!("proof {proof} names {work}, which has no record"),
                ));
            }
        }
    }
    found
}

/// Checks of a proposed record against the approved one on `main`.
#[must_use]
pub fn against_approved(approved: &GoalRecord, proposed: &GoalRecord) -> Vec<GoalError> {
    let mut found = Vec::new();
    let before: BTreeMap<&str, &Delivery> = approved
        .deliveries
        .iter()
        .map(|d| (d.id.as_str(), d))
        .collect();
    for delivery in &proposed.deliveries {
        let Some(old) = before.get(delivery.id.as_str()) else {
            continue;
        };
        let place = format!("deliveries[{}]", delivery.id);
        match (&old.due, &delivery.due) {
            (Some(old_due), Some(new_due)) => {
                if old_due.first != new_due.first {
                    found.push(error(
                        GoalErrorKey::FirstDateChanged,
                        &place,
                        format!("the first due date changed from {} to {}; add a move with a reason instead", old_due.first, new_due.first),
                    ));
                }
                let kept = new_due.moves.len() >= old_due.moves.len()
                    && old_due
                        .moves
                        .iter()
                        .zip(&new_due.moves)
                        .all(|(a, b)| a == b);
                if !kept {
                    found.push(error(
                        GoalErrorKey::MoveChanged,
                        &place,
                        "a recorded move was removed or changed; moves are only added at the end",
                    ));
                }
            }
            (Some(old_due), None) => found.push(error(
                GoalErrorKey::MoveChanged,
                &place,
                format!(
                    "the due date {} was removed; a due date, once set, only moves",
                    old_due.current()
                ),
            )),
            (None, _) => {}
        }
    }
    found
}

/// One line that says what changes in the goal if `proposed` replaces
/// `approved`.
#[must_use]
pub fn change_line(approved: Option<&GoalRecord>, proposed: &GoalRecord) -> String {
    let Some(approved) = approved else {
        let count =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        return format!(
            "Goal change: a first goal record is proposed, with {} and {}.",
            count(proposed.finished_when.len(), "condition", "conditions"),
            count(proposed.deliveries.len(), "delivery", "deliveries")
        );
    };
    let mut parts: Vec<String> = Vec::new();
    if approved.statement != proposed.statement {
        parts.push("the goal statement changes".to_string());
    }
    match (&approved.decision, &proposed.decision) {
        (None, Some(_)) => parts.push("a decision by question and answer is added".to_string()),
        (Some(_), None) => parts.push("the decision by question and answer is removed".to_string()),
        (Some(old), Some(new)) if old != new => {
            parts.push("the decision by question and answer changes".to_string());
        }
        _ => {}
    }
    let old: BTreeMap<&str, _> = approved
        .finished_when
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect();
    let new: BTreeMap<&str, _> = proposed
        .finished_when
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect();
    for (id, condition) in &new {
        match old.get(id) {
            None => parts.push(format!("condition {id} is added")),
            Some(before) if before != condition => parts.push(format!("condition {id} changes")),
            Some(_) => {}
        }
    }
    parts.extend(
        old.keys()
            .filter(|id| !new.contains_key(*id))
            .map(|id| format!("condition {id} is removed")),
    );
    let old: BTreeMap<&str, &Delivery> = approved
        .deliveries
        .iter()
        .map(|d| (d.id.as_str(), d))
        .collect();
    for delivery in &proposed.deliveries {
        match old.get(delivery.id.as_str()) {
            None => parts.push(format!("delivery {} is added", delivery.id)),
            Some(before) => parts.extend(delivery_changes(before, delivery)),
        }
    }
    let kept: BTreeSet<&str> = proposed.deliveries.iter().map(|d| d.id.as_str()).collect();
    parts.extend(
        old.keys()
            .filter(|id| !kept.contains(*id))
            .map(|id| format!("delivery {id} is removed")),
    );
    if parts.is_empty() {
        "Goal change: none.".to_string()
    } else {
        format!("Goal change: {}.", parts.join("; "))
    }
}

fn delivery_changes(before: &Delivery, after: &Delivery) -> Vec<String> {
    let id = &after.id;
    let mut parts = Vec::new();
    if before.outcome != after.outcome {
        parts.push(format!("{id} outcome changes"));
    }
    if before.priority != after.priority {
        parts.push(format!(
            "{id} priority {} to {}",
            before.priority.as_str(),
            after.priority.as_str()
        ));
    }
    let old_counts: BTreeMap<&str, _> = before
        .counts
        .iter()
        .map(|count| (count.name.as_str(), count))
        .collect();
    let new_counts: BTreeMap<&str, _> = after
        .counts
        .iter()
        .map(|count| (count.name.as_str(), count))
        .collect();
    for (name, count) in &new_counts {
        match old_counts.get(name) {
            None => parts.push(format!("{id} adds count {name} (wanted {})", count.wanted)),
            Some(old) if old.wanted != count.wanted => parts.push(format!(
                "{id} count {name} wanted {} to {}",
                old.wanted, count.wanted
            )),
            Some(old) if old != count => parts.push(format!("{id} count {name} changes")),
            Some(_) => {}
        }
    }
    for name in old_counts
        .keys()
        .filter(|name| !new_counts.contains_key(*name))
    {
        parts.push(format!("{id} drops count {name}"));
    }
    if before.standing != after.standing {
        parts.push(if after.standing {
            format!("{id} becomes standing")
        } else {
            format!("{id} is no longer standing")
        });
    }
    match (before.current_due(), after.current_due()) {
        (None, Some(due)) => parts.push(format!("{id} due date set to {due}")),
        (Some(old), Some(new)) if old != new => {
            let step = after.due.as_ref().and_then(|due| due.moves.last());
            let moves = after.due.as_ref().map_or(0, |due| due.moves.len());
            parts.push(format!(
                "{id} due {old} to {new} (move {moves}: {})",
                step.map_or("", |step| step.reason.as_str())
            ));
        }
        _ => {}
    }
    let old: BTreeSet<&WorkId> = before.scope.iter().collect();
    let new: BTreeSet<&WorkId> = after.scope.iter().collect();
    let added: Vec<String> = new.difference(&old).map(ToString::to_string).collect();
    let dropped: Vec<String> = old.difference(&new).map(ToString::to_string).collect();
    if !added.is_empty() {
        parts.push(format!("{id} adds {}", added.join(", ")));
    }
    if !dropped.is_empty() {
        parts.push(format!("{id} drops {}", dropped.join(", ")));
    }
    if before.proven_by != after.proven_by {
        let proof: Vec<String> = after.proven_by.iter().map(ToString::to_string).collect();
        parts.push(format!("{id} proof becomes {}", proof.join(", ")));
    }
    parts
}

/// The result of `codeflow goal check`, for the screen and for `--json`.
#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    pub path: String,
    /// The ref the approved version was read from; `None` on `main` itself.
    pub approved_ref: Option<String>,
    pub problems: Vec<GoalError>,
    pub damaged_records: Vec<String>,
    /// The one-line change against the approved version.
    pub change: Option<String>,
}

impl CheckReport {
    #[must_use]
    pub fn passed(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Check `text` against `records` and against `approved_text`, the version
/// on `approved_ref` (`None` text when that ref has no goal record yet).
#[must_use]
pub fn check_text(
    text: &str,
    records: &Records,
    approved_ref: Option<&str>,
    approved_text: Option<&str>,
) -> CheckReport {
    let mut report = CheckReport {
        path: GOAL_PATH.to_string(),
        approved_ref: approved_ref.map(str::to_string),
        problems: Vec::new(),
        damaged_records: records.damaged.clone(),
        change: None,
    };
    let proposed = match parse(text) {
        Ok(record) => record,
        Err(refusals) => {
            report.problems = refusals;
            return report;
        }
    };
    report.problems.extend(problems(&proposed));
    report.problems.extend(against_records(&proposed, records));
    let Some(base) = approved_ref else {
        return report;
    };
    let approved = match approved_text.map(parse) {
        None => None,
        Some(Ok(record)) => Some(record),
        Some(Err(_)) => {
            report.problems.push(error(
                GoalErrorKey::Parse,
                "record",
                format!("the goal record on {base} does not parse, so the change cannot be compared; repair it on main first"),
            ));
            return report;
        }
    };
    if let Some(approved) = &approved {
        report
            .problems
            .extend(against_approved(approved, &proposed));
    }
    if approved.as_ref() != Some(&proposed) {
        report.change = Some(change_line(approved.as_ref(), &proposed));
    }
    report
}

/// The refs read as `main`, in order.
pub const MAIN_REFS: &[&str] = &["refs/remotes/origin/main", "refs/heads/main"];

/// `codeflow goal check`: the record in the working tree. On any branch
/// other than `main`, or with `base`, it is also compared with the version
/// on that ref.
///
/// # Errors
/// Returns why the repository or the record cannot be read at all.
pub fn check(root: &Path, base: Option<&str>) -> Result<CheckReport, String> {
    let repo = Repository::discover(root)
        .map_err(|failure| format!("not a Git repository: {}", failure.message()))?;
    let workdir = repo.workdir().unwrap_or(root).to_path_buf();
    let text = match super::read_in_checkout(&workdir, GOAL_PATH) {
        Ok(bytes) => {
            String::from_utf8(bytes).map_err(|_| format!("{GOAL_PATH} is not UTF-8 text"))?
        }
        Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("there is no goal record at {GOAL_PATH}"));
        }
        Err(failure) => return Err(format!("cannot read {GOAL_PATH}: {failure}")),
    };
    let records = Records::read(&workdir)?;
    let names: Vec<&str> = base.map_or_else(|| MAIN_REFS.to_vec(), |name| vec![name]);
    // Only a name that does not exist moves on to the next; a main that
    // exists but cannot be read is an error, so the check never drops the
    // comparison with the approved goal because of a damaged ref.
    let mut found = None;
    for name in &names {
        let object = match repo.revparse_single(name) {
            Ok(object) => object,
            Err(failure) if failure.code() == git2::ErrorCode::NotFound => continue,
            Err(failure) => {
                return Err(format!(
                    "cannot read {name}: {}",
                    super::git_reason(&failure)
                ))
            }
        };
        let commit = object.peel_to_commit().map_err(|failure| {
            format!(
                "{name} does not name a commit: {}",
                super::git_reason(&failure)
            )
        })?;
        found = Some((*name, commit.id()));
        break;
    }
    let (name, oid) = match (found, base) {
        (Some(found), _) => found,
        (None, Some(name)) => return Err(format!("the base {name} does not exist")),
        (None, None) => return Ok(check_text(&text, &records, None, None)),
    };
    let on_main = base.is_none() && current_branch(&repo).as_deref() == Some("main");
    if on_main {
        return Ok(check_text(&text, &records, None, None));
    }
    let approved = goal_at(&repo, oid)?;
    Ok(check_text(&text, &records, Some(name), approved.as_deref()))
}

// ---------------------------------------------------------------------------
// Git reads
// ---------------------------------------------------------------------------

fn goal_blob(repo: &Repository, commit: Oid) -> Result<Option<Oid>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|commit| commit.tree())
        .map_err(|failure| {
            format!(
                "cannot read the tree of {commit}: {}",
                super::git_reason(&failure)
            )
        })?;
    match tree.get_path(Path::new(GOAL_PATH)) {
        Ok(entry) => Ok(Some(entry.id())),
        Err(failure) if failure.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(failure) => Err(format!(
            "cannot read {GOAL_PATH} at {commit}: {}",
            super::git_reason(&failure)
        )),
    }
}

/// The goal record in the tree of `commit`.
///
/// # Errors
/// Returns why the tree or the file cannot be read.
pub fn goal_at(repo: &Repository, commit: Oid) -> Result<Option<String>, String> {
    let Some(blob) = goal_blob(repo, commit)? else {
        return Ok(None);
    };
    let bytes = super::read_blob_limited(repo, blob)
        .map_err(|failure| format!("cannot read {GOAL_PATH} at {commit}: {failure}"))?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{GOAL_PATH} at {commit} is not UTF-8 text"))
}

fn current_branch(repo: &Repository) -> Option<String> {
    let head = repo.head().ok()?;
    head.is_branch()
        .then(|| head.shorthand().ok().map(str::to_string))
        .flatten()
}

/// The newest commit on the first-parent history of `main` that changed
/// the goal record. A merge or a pull request number in a subject is no
/// person's approval, so the value stays empty and the reason says since
/// when the version is on main and by which commit. The walk refuses grafts
/// and replace refs and stops at a shallow boundary, which gives
/// `shallow_history`.
fn approval(repo: &Repository, main_name: &str, main: Oid) -> Fact<GoalApproval> {
    let missing = |key: ReasonKey, detail: String| Fact {
        value: None,
        source: Some("git".to_string()),
        visibility: Some(Visibility::Repository),
        missing: Some(reason(key, detail)),
    };
    let found = (|| -> Result<Option<(git2::Commit<'_>, Oid)>, String> {
        history::check(repo).map_err(|failure| super::git_reason(&failure))?;
        let Some(version) = goal_blob(repo, main)? else {
            return Ok(None);
        };
        let mut walk = history::revwalk(repo).map_err(|failure| super::git_reason(&failure))?;
        walk.push(main)
            .map_err(|failure| super::git_reason(&failure))?;
        walk.simplify_first_parent()
            .map_err(|failure| super::git_reason(&failure))?;
        for next in walk {
            let oid = next.map_err(|failure| {
                format!(
                    "the history of {main_name} could not be read: {}",
                    super::git_reason(&failure)
                )
            })?;
            let commit = repo
                .find_commit(oid)
                .map_err(|failure| super::git_reason(&failure))?;
            let parent = history::parents(repo, &commit)
                .map_err(|failure| super::git_reason(&failure))?
                .first()
                .copied();
            let before = match parent {
                Some(parent) => goal_blob(repo, parent)?,
                None => None,
            };
            if goal_blob(repo, oid)? != before {
                return Ok(Some((commit, version)));
            }
        }
        Err(format!(
            "the change that brought the goal record to {main_name} was not found"
        ))
    })();
    let (commit, _) = match found {
        Ok(Some(found)) => found,
        Ok(None) => {
            let short = main.to_string();
            return missing(
                ReasonKey::NoGoalRecord,
                format!("no {GOAL_PATH} on {main_name} at {}", &short[..12]),
            );
        }
        Err(detail) => return missing(ReasonKey::ShallowHistory, detail),
    };
    let subject = commit
        .summary()
        .ok()
        .flatten()
        .unwrap_or_default()
        .to_string();
    // Parents come through the guarded reader; a direct count is refused by
    // `tests/history_read_scan.rs`.
    let parents = match history::parents(repo, &commit) {
        Ok(parents) => parents.len(),
        Err(failure) => return missing(ReasonKey::ShallowHistory, super::git_reason(&failure)),
    };
    let pr = if parents > 1 {
        merge_pr(&subject)
    } else {
        squash_pr(&subject)
    };
    let how = match (parents > 1, pr) {
        (true, Some(pr)) => format!("the merge {} of pull request #{pr}", commit.id()),
        (true, None) => format!("the merge {}", commit.id()),
        (false, Some(pr)) => format!("the commit {} of pull request #{pr}", commit.id()),
        (false, None) => format!("the commit {}", commit.id()),
    };
    let seconds = commit.committer().when().seconds();
    let since = crate::registry::rfc3339_from_epoch_secs(u64::try_from(seconds).unwrap_or(0));
    // A merge commit, or a subject that names a pull request, records that
    // the change reached main; it names no person's decision. No source
    // read here names one, so the approval is not shown: the reason says
    // what is known. `GoalApproval` stays for a source that names one.
    missing(
        ReasonKey::NoApproval,
        format!(
            "on {main_name} since {since} by {how}; no source names a person's approval of this version"
        ),
    )
}

fn merge_pr(subject: &str) -> Option<u64> {
    let rest = subject.strip_prefix("Merge pull request #")?;
    rest.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

fn squash_pr(subject: &str) -> Option<u64> {
    let inner = subject.trim_end().strip_suffix(')')?;
    let start = inner.rfind("(#")?;
    inner[start + 2..].parse().ok()
}

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

/// Read the goal record from `main` and build its view, with every state
/// calculated by `state::proof_state`, `state::delivery_state` and
/// `state::next_delivery`. Called by `export::collect`; `goal show` prints
/// the `goal` of that export.
///
/// `working` is the text of the goal record in the working tree, or `None`
/// when there is none. The export passes `None` with `--at`, which reads
/// no working tree, so `proposal` is then `null`. [`working_text`] reads it.
///
/// `as_of` is the export's `repository.as_of` (`YYYY-MM-DDTHH:MM:SSZ`); a
/// count older than its age limit at that time is shown as unknown.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn view(
    repo: &Repository,
    working: Option<&str>,
    main: Option<(&str, Oid)>,
    records: &Result<Records, String>,
    facts: &Facts,
    as_of: &str,
) -> Fact<GoalView> {
    let Some((name, oid)) = main else {
        return Fact {
            value: None,
            source: Some("git".to_string()),
            visibility: None,
            missing: Some(reason(
                ReasonKey::NoGoalRecord,
                "no main branch: the approved goal is read from main",
            )),
        };
    };
    let source = Some(format!("record:{GOAL_PATH}@{oid}"));
    let damaged = |detail: String| Fact {
        value: None,
        source: source.clone(),
        visibility: Some(Visibility::Repository),
        missing: Some(reason(ReasonKey::GoalRecordDamaged, detail)),
    };
    let approved_text = match goal_at(repo, oid) {
        Ok(text) => text,
        Err(detail) => return damaged(detail),
    };
    let proposal = proposal(working, approved_text.as_deref());
    let Some(approved_text) = approved_text else {
        let short = oid.to_string();
        let absent = format!("no {GOAL_PATH} on {name} at {}", &short[..12]);
        let detail = match &proposal {
            Some(change) => format!("{absent}; proposed here: {change}"),
            None => absent,
        };
        return Fact {
            value: None,
            source,
            visibility: Some(Visibility::Repository),
            missing: Some(reason(ReasonKey::NoGoalRecord, detail)),
        };
    };
    let record = match parse(&approved_text) {
        Ok(record) => record,
        Err(refusals) => {
            let details: Vec<String> = refusals
                .iter()
                .map(|refusal| format!("{:?} {refusal}", refusal.key))
                .collect();
            return damaged(format!(
                "the goal record on {name} is refused: {}",
                details.join("; ")
            ));
        }
    };
    // The same checks as `codeflow goal check`: a goal that fails them is
    // damaged, never used.
    let mut failed = problems(&record);
    match records {
        Ok(records) => failed.extend(against_records(&record, records)),
        Err(why) => {
            return damaged(format!(
                "the goal record on {name} cannot be checked against the records: {why}"
            ))
        }
    }
    if !failed.is_empty() {
        let details: Vec<String> = failed
            .iter()
            .map(|refusal| format!("{:?} {refusal}", refusal.key))
            .collect();
        return damaged(format!(
            "the goal record on {name} fails goal check: {}",
            details.join("; ")
        ));
    }
    let proof_view = |proof: &Proof| ProofView {
        proof: proof.to_string(),
        state: state::proof_state(proof, facts),
    };
    let finished_when = record
        .finished_when
        .iter()
        .map(|condition| {
            let proven_by: Vec<ProofView> = condition.proven_by.iter().map(proof_view).collect();
            let state = if proven_by.is_empty() {
                super::model::Calculated {
                    value: super::model::State::Unknown,
                    reasons: vec![reason(
                        ReasonKey::ProofUnknown,
                        "the condition names no proof",
                    )],
                }
            } else {
                state::combine(
                    proven_by
                        .iter()
                        .map(|view| (view.proof.clone(), view.state.clone()))
                        .collect(),
                )
            };
            ConditionView {
                id: condition.id.clone(),
                text: condition.text.clone(),
                proven_by,
                state,
            }
        })
        .collect();
    let deliveries = record
        .deliveries
        .iter()
        .map(|delivery| DeliveryView {
            id: delivery.id.clone(),
            outcome: delivery.outcome.clone(),
            priority: delivery.priority.as_str().to_string(),
            due: delivery.due.as_ref().map(|due| DueView {
                first: due.first.clone(),
                current: due.current().to_string(),
                moves: due
                    .moves
                    .iter()
                    .map(|step| DueMoveView {
                        to: step.to.clone(),
                        reason: step.reason.clone(),
                    })
                    .collect(),
            }),
            scope: delivery.scope.iter().map(ToString::to_string).collect(),
            proven_by: delivery.proven_by.iter().map(proof_view).collect(),
            standing: delivery.standing,
            counts: delivery
                .counts
                .iter()
                .map(|count| count_view(repo, oid, count, as_of))
                .collect(),
            state: if delivery.standing {
                standing_state()
            } else {
                state::delivery_state(delivery, facts)
            },
        })
        .collect();
    // A standing delivery never ends, so it is never the next delivery: it
    // would hold that place for ever once the others are done.
    let finite: Vec<Delivery> = record
        .deliveries
        .iter()
        .filter(|delivery| !delivery.standing)
        .cloned()
        .collect();
    Fact {
        value: Some(GoalView {
            statement: record.statement.clone(),
            approval: approval(repo, name, oid),
            decision: decision_fact(record.decision.as_ref(), source.clone()),
            proposal,
            finished_when,
            deliveries,
            next_delivery: state::next_delivery(&finite, facts),
        }),
        source,
        visibility: Some(Visibility::Repository),
        missing: None,
    }
}

/// The decision by a question and an answer on an item, as the record names
/// it. `CodeFlow` checks only the form and stores the references; an adapter
/// (such as the one of Agent Fleet) reads the two events again. Without a
/// decision the fact has no value and the reason `not_checked`.
fn decision_fact(decision: Option<&Decision>, source: Option<String>) -> Fact<DecisionView> {
    match decision {
        Some(decision) => Fact {
            value: Some(DecisionView {
                question_event: decision.question_event.clone(),
                answer_event: decision.answer_event.clone(),
                answered_at: decision.answered_at.clone(),
            }),
            source,
            visibility: Some(Visibility::Repository),
            missing: None,
        },
        None => Fact {
            value: None,
            source,
            visibility: Some(Visibility::Repository),
            missing: Some(reason(
                ReasonKey::NotChecked,
                "the goal record names no question and answer event",
            )),
        },
    }
}

/// The goal record in the working tree under `repo_root`, or `None` when
/// there is none. The export calls it without `--at` and passes the result
/// to [`view`].
#[must_use]
pub fn working_text(repo_root: &Path) -> Option<String> {
    // A link in any part of the path reads as no proposal; the goal itself
    // comes from main, so this hides no state.
    super::read_in_checkout(repo_root, GOAL_PATH)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

/// A file in the tree of `commit`, or `None` when that tree has none.
fn file_at(repo: &Repository, commit: Oid, path: &str) -> Result<Option<Vec<u8>>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|commit| commit.tree())
        .map_err(|failure| {
            format!(
                "cannot read the tree of {commit}: {}",
                super::git_reason(&failure)
            )
        })?;
    let entry = match tree.get_path(Path::new(path)) {
        Ok(entry) => entry,
        Err(failure) if failure.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(failure) => {
            return Err(format!(
                "cannot read {path} at {commit}: {}",
                super::git_reason(&failure)
            ))
        }
    };
    super::refuse_link_entry(&entry, path, commit)?;
    super::read_blob_limited(repo, entry.id())
        .map(Some)
        .map_err(|failure| format!("cannot read {path} at {commit}: {failure}"))
}

/// Seconds since 1970 of a UTC time written `YYYY-MM-DDTHH:MM:SSZ`.
fn utc_seconds(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 20
        || bytes[10] != b'T'
        || bytes[19] != b'Z'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    check_date(&text[..10]).ok()?;
    let number = |range: std::ops::Range<usize>| text[range].parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // Days from civil (H. Hinnant), the inverse of the registry's converter.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// One count with the number its file gives now. A count never makes a
/// state: it is shown beside the delivery only.
///
/// - not older than the limit: `reported`, because the number comes from a
///   file and this program did not count it. The file names a command, a
///   file or a person as its source; a person's name is not shown until
///   the people setting (TSK-1792) allows names. `measured` is kept for a
///   number this program counts itself, and no count does that yet;
/// - no file, a file that does not parse, no source, a time that is not
///   UTC or lies after `as_of`, or older than the limit: `unknown`, with the
///   reason and no number.
fn count_view(repo: &Repository, main: Oid, count: &Count, as_of: &str) -> CountView {
    let max_age_hours = count.max_age_hours.unwrap_or(COUNT_MAX_AGE_HOURS);
    let source = Some(format!("record:{}@{main}", count.file));
    let unknown = |key: ReasonKey, detail: String| CountView {
        name: count.name.clone(),
        wanted: count.wanted,
        file: count.file.clone(),
        max_age_hours,
        trust: CountTrust::Unknown,
        now: Fact {
            value: None,
            source: source.clone(),
            visibility: Some(Visibility::Repository),
            missing: Some(reason(key, detail)),
        },
    };
    let bytes = match file_at(repo, main, &count.file) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return unknown(ReasonKey::NoCount, format!("{} is not on main", count.file)),
        Err(detail) => return unknown(ReasonKey::NoCount, detail),
    };
    let file: CountFile = match crate::strict_json::parse_strict_json(&bytes) {
        Ok(file) => file,
        // Fixed words: the parser's message can quote the file.
        Err(_) => {
            return unknown(
                ReasonKey::NoCount,
                format!(
                    "{} is not a count file: not the expected strict JSON form",
                    count.file
                ),
            )
        }
    };
    let Some(by) = &file.by else {
        return unknown(
            ReasonKey::NoCount,
            format!(
                "{} names no command, file or person that gave the number",
                count.file
            ),
        );
    };
    let (Some(at), Some(now)) = (utc_seconds(&file.at), utc_seconds(as_of)) else {
        return unknown(
            ReasonKey::NoCount,
            format!(
                "{}: the time {:?} or as_of {as_of:?} is not a UTC time",
                count.file, file.at
            ),
        );
    };
    if at > now {
        return unknown(
            ReasonKey::NoCount,
            format!(
                "{}: the number was taken at {}, after as_of {as_of}",
                count.file, file.at
            ),
        );
    }
    if now - at > i64::from(max_age_hours) * 3600 {
        return unknown(
            ReasonKey::SourceOld,
            format!(
                "{}: the number was taken at {}, more than {max_age_hours} hours before {as_of}",
                count.file, file.at
            ),
        );
    }
    let (trust, by_command, by_file) = match by {
        CountSource::Command(command) => (CountTrust::Reported, Some(command.clone()), None),
        CountSource::File(path) => (CountTrust::Reported, None, Some(path.clone())),
        CountSource::Person(_) => (CountTrust::Reported, None, None),
    };
    CountView {
        name: count.name.clone(),
        wanted: count.wanted,
        file: count.file.clone(),
        max_age_hours,
        trust,
        now: Fact {
            value: Some(CountReading {
                value: file.value,
                at: file.at.clone(),
                by_command,
                by_file,
            }),
            source,
            visibility: Some(Visibility::Repository),
            missing: None,
        },
    }
}

/// The state of a standing delivery: always `in_progress` with the reason
/// `standing`, whatever its scope says, so it is never shown as done.
fn standing_state() -> super::model::Calculated<super::model::State> {
    super::model::Calculated {
        value: super::model::State::InProgress,
        reasons: vec![reason(
            ReasonKey::Standing,
            "a standing delivery is ongoing and has no end",
        )],
    }
}

/// The working tree's change against the version on `main`, as one line.
fn proposal(working: Option<&str>, approved: Option<&str>) -> Option<String> {
    let normal = |text: &str| text.replace("\r\n", "\n");
    if working.map(normal) == approved.map(normal) {
        return None;
    }
    match (working, approved) {
        (None, Some(_)) => Some("the goal record is deleted".to_string()),
        (None, None) => None,
        (Some(text), approved) => Some(match parse(text) {
            Ok(proposed) => change_line(
                approved.and_then(|text| parse(text).ok()).as_ref(),
                &proposed,
            ),
            Err(_) => "a goal record that is refused; run codeflow goal check".to_string(),
        }),
    }
}

/// What a delivery still needs: each proof of it (its scope when it names
/// none) that is not Done, with its state and reasons.
#[must_use]
pub fn missing_for(delivery: &DeliveryView) -> Vec<&ProofView> {
    delivery
        .proven_by
        .iter()
        .filter(|view| view.state.value != super::model::State::Done)
        .collect()
}

/// The text a person reads, made from the same view as `--json`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render(
    goal: &Fact<GoalView>,
    scope_states: &dyn Fn(&str) -> Option<super::model::Calculated<super::model::State>>,
) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let Some(view) = &goal.value else {
        let why = goal
            .missing
            .as_ref()
            .map_or("no reason given", |missing| missing.detail.as_str());
        let _ = writeln!(out, "Goal: unknown ({why})");
        return out;
    };
    if let Some(change) = &view.proposal {
        let _ = writeln!(out, "1 change proposed, not approved yet: {change}");
    }
    let _ = writeln!(out, "Goal: {}", view.statement);
    if let Some(source) = &goal.source {
        let _ = writeln!(out, "Read from {source}");
    }
    match (&view.approval.value, &view.approval.missing) {
        (Some(approval), _) => {
            let pr = approval
                .pr
                .map_or_else(String::new, |pr| format!(" of pull request #{pr}"));
            let account = match (&approval.account, approval.kind) {
                (Some(account), _) => {
                    format!(", merge commit author {account} (Git does not prove who this is)")
                }
                (None, ApprovalKind::Squash) => {
                    ", a squash merge does not name who merged it".to_string()
                }
                (None, _) => {
                    ", names are not shown until the people setting allows them".to_string()
                }
            };
            let kind = match approval.kind {
                ApprovalKind::Merge => "merge",
                ApprovalKind::Squash => "squash merge",
                ApprovalKind::Direct => "commit",
            };
            let _ = writeln!(
                out,
                "Approved by the {kind} {}{pr} on {}{account}",
                &approval.commit[..12.min(approval.commit.len())],
                approval.time
            );
        }
        (None, Some(missing)) if missing.key == ReasonKey::NoApproval => {
            let _ = writeln!(out, "Approval not shown: {}", missing.detail);
        }
        (None, Some(missing)) => {
            let _ = writeln!(out, "Approval: unknown ({})", missing.detail);
        }
        (None, None) => {}
    }
    match (&view.decision.value, &view.decision.missing) {
        (Some(decision), _) => {
            let _ = writeln!(
                out,
                "Decision: question {}, answer {} at {} (not checked by CodeFlow)",
                decision.question_event, decision.answer_event, decision.answered_at
            );
        }
        (None, Some(missing)) => {
            let _ = writeln!(out, "Decision: not checked ({})", missing.detail);
        }
        (None, None) => {}
    }
    let _ = writeln!(out, "\nFinished when:");
    for condition in &view.finished_when {
        let _ = writeln!(
            out,
            "  [{}] {}: {}",
            condition.state.value.words(),
            condition.id,
            condition.text
        );
    }
    let _ = writeln!(out, "\nDeliveries:");
    for delivery in &view.deliveries {
        let due = delivery.due.as_ref().map_or_else(
            || "no due date".to_string(),
            |due| {
                if due.moves.is_empty() {
                    format!("due {}", due.current)
                } else {
                    format!(
                        "due {} (first {}, moved {} times)",
                        due.current,
                        due.first,
                        due.moves.len()
                    )
                }
            },
        );
        let shown = if delivery.standing {
            "Standing"
        } else {
            delivery.state.value.words()
        };
        let due = if delivery.standing {
            "ongoing".to_string()
        } else {
            due
        };
        let _ = writeln!(
            out,
            "  [{shown}] {} ({}, {due}): {}",
            delivery.id, delivery.priority, delivery.outcome
        );
        for count in &delivery.counts {
            let line = match (&count.now.value, count.trust) {
                (Some(now), CountTrust::Measured) => {
                    format!("{} (Measured by CodeFlow at {})", now.value, now.at)
                }
                (Some(now), _) => match (now.by_command.as_deref(), now.by_file.as_deref()) {
                    (Some(by), _) | (None, Some(by)) => format!(
                        "{} (Reported in {}, from {by}, at {})",
                        now.value, count.file, now.at
                    ),
                    (None, None) => format!(
                        "{} (Reported in {}, typed by a person, at {})",
                        now.value, count.file, now.at
                    ),
                },
                (None, _) => {
                    let why = count
                        .now
                        .missing
                        .as_ref()
                        .map_or("", |missing| missing.detail.as_str());
                    format!("Unknown ({why})")
                }
            };
            let _ = writeln!(
                out,
                "      count {}: {line}; wanted {}",
                count.name, count.wanted
            );
        }
    }
    match view
        .next_delivery
        .value
        .as_deref()
        .and_then(|id| view.deliveries.iter().find(|d| d.id == id))
    {
        Some(next) => {
            let why: Vec<&str> = view
                .next_delivery
                .reasons
                .iter()
                .map(|r| r.detail.as_str())
                .collect();
            let _ = writeln!(out, "\nNext delivery: {} ({})", next.id, why.join("; "));
            for item in missing_for(next) {
                let reasons: Vec<&str> = item
                    .state
                    .reasons
                    .iter()
                    .map(|r| r.detail.as_str())
                    .collect();
                let _ = writeln!(
                    out,
                    "  still missing: {} [{}] {}",
                    item.proof,
                    item.state.value.words(),
                    reasons.join("; ")
                );
            }
            if next.proven_by.is_empty() {
                for id in &next.scope {
                    if let Some(state) =
                        scope_states(id).filter(|state| state.value != super::model::State::Done)
                    {
                        let _ = writeln!(out, "  still missing: {id} [{}]", state.value.words());
                    }
                }
            }
        }
        None => {
            let _ = writeln!(out, "\nNext delivery: none; every delivery is done.");
        }
    }
    out
}
