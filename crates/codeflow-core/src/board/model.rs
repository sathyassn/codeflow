//! The types both halves of the board share: the goal record as a person
//! writes it, and the calculated states with their reasons.
//!
//! This file follows `target/unit/types.md` of the export session as
//! changed by `target/unit/types-changes.md` (agreed 25 December 2026):
//! the record has no approval field, a delivery may have no due date, and
//! it may name no task when it names its proof.

use std::fmt;

use serde::{Deserialize, Serialize};

/// `project-management/goal.md`, front matter, as written by a person.
/// It holds no state and no approval: both are calculated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalRecord {
    pub statement: String,
    pub finished_when: Vec<Condition>,
    pub deliveries: Vec<Delivery>,
    /// The question and the answer by which a person approved this version
    /// on an item, when the approval was given that way. `CodeFlow` checks
    /// only their form; Agent Fleet reads the events again to check them.
    #[serde(default)]
    pub decision: Option<Decision>,
}

/// References to the question event and the answer event of an item, each
/// written `<source>:<item>/<event>`, and the time of the answer. No device
/// id or device name: the repository can be public.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub question_event: String,
    pub answer_event: String,
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub answered_at: String,
}

/// A condition under which the goal is finished, and what proves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    /// Unique among conditions and deliveries.
    pub id: String,
    pub text: String,
    /// Empty is allowed and gives `Unknown`.
    #[serde(default)]
    pub proven_by: Vec<Proof>,
}

/// One outcome the goal needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    /// Unique among conditions and deliveries.
    pub id: String,
    pub outcome: String,
    pub priority: Priority,
    /// `None` while no day is decided.
    #[serde(default)]
    pub due: Option<Due>,
    /// The tasks or epics that make up the delivery. May be empty only when
    /// `proven_by` is not.
    #[serde(default)]
    pub scope: Vec<WorkId>,
    /// What proves the delivery done; empty means "every item of scope".
    #[serde(default)]
    pub proven_by: Vec<Proof>,
    /// A standing delivery is ongoing work with no end, such as upkeep. It
    /// needs no scope and no proof, has no due date, is never done and is
    /// never the next delivery.
    #[serde(default)]
    pub standing: bool,
    /// Numbers that are not tasks, such as open dependency alerts. A count
    /// is shown beside the delivery and never makes its state.
    #[serde(default)]
    pub counts: Vec<Count>,
}

/// One count of a delivery, as a person writes it in the goal record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Count {
    /// Unique within the delivery; lowercase letters, digits, dots and hyphens.
    pub name: String,
    /// The number wanted.
    pub wanted: u64,
    /// The file on `main` that holds the number now, relative to the
    /// repository root.
    pub file: String,
    /// How old the number may be before it is shown as unknown; 24 when
    /// absent.
    #[serde(default)]
    pub max_age_hours: Option<u32>,
}

/// The age limit of a count when the record gives none.
pub const COUNT_MAX_AGE_HOURS: u32 = 24;

/// The file a count points to: the number now, who or what produced it,
/// and when. Written by a command or a person; read from `main`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CountFile {
    pub value: i64,
    /// When the number was taken, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: String,
    /// What produced the number. Absent: the number is shown as unknown.
    #[serde(default)]
    pub by: Option<CountSource>,
}

/// Exactly one of: the command that produced the number, the file it was
/// read from, or the person who typed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CountSource {
    Command(String),
    File(String),
    Person(String),
}

impl Delivery {
    /// The due date in force, or `None` without a due date.
    #[must_use]
    pub fn current_due(&self) -> Option<&str> {
        self.due.as_ref().map(Due::current)
    }
}

/// Critical first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    Critical,
    High,
    Normal,
    Low,
}

impl Priority {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Normal => "normal",
            Self::Low => "low",
        }
    }
}

/// A due date: the first date, which never changes, and each move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Due {
    /// `YYYY-MM-DD`.
    pub first: String,
    /// Oldest first.
    #[serde(default)]
    pub moves: Vec<DueMove>,
}

impl Due {
    /// The date in force: the last move, else `first`. `YYYY-MM-DD` sorts
    /// as text.
    #[must_use]
    pub fn current(&self) -> &str {
        self.moves
            .last()
            .map_or(self.first.as_str(), |step| step.to.as_str())
    }
}

/// One move of a due date: the new date and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DueMove {
    pub to: String,
    pub reason: String,
}

/// A task or an epic.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkId {
    Task(String),
    Epic(String),
}

impl WorkId {
    /// Read `TSK-NNN` or `EPC-NNN`.
    ///
    /// # Errors
    /// Returns why the text is neither.
    pub fn parse(text: &str) -> Result<Self, String> {
        if is_record_id(text, "TSK-") {
            Ok(Self::Task(text.to_string()))
        } else if is_record_id(text, "EPC-") {
            Ok(Self::Epic(text.to_string()))
        } else {
            Err(format!(
                "{text:?} is not a task (TSK-NNN) or an epic (EPC-NNN)"
            ))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Task(id) | Self::Epic(id) => id,
        }
    }
}

impl fmt::Display for WorkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One proof, written as a string in the record: `TSK-1741`, `EPC-064`,
/// `test:docs-portal`, `merge:TSK-1741`, `release:v4.3.0`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Proof {
    /// A task or an epic: proven when it is Done.
    Work(WorkId),
    /// A test target: proven by a passed full run of the `main` commit read.
    Test(String),
    /// The merge of a task on `main`, whatever its record says.
    Merge(String),
    /// A tag that exists and points to a commit on `main`.
    Release(String),
}

impl Proof {
    /// Read one proof item.
    ///
    /// # Errors
    /// Returns why the item is not one of the forms above.
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Ok(work) = WorkId::parse(text) {
            return Ok(Self::Work(work));
        }
        let Some((kind, value)) = text.split_once(':') else {
            return Err(format!(
                "{text:?} is not a proof; use TSK-NNN, EPC-NNN, test:<target>, merge:TSK-NNN or release:<tag>"
            ));
        };
        if value.is_empty() || value.trim() != value {
            return Err(format!("{text:?} has no value after {kind}:"));
        }
        match kind {
            "test" => Ok(Self::Test(value.to_string())),
            "merge" if is_record_id(value, "TSK-") => Ok(Self::Merge(value.to_string())),
            "merge" => Err(format!("{text:?} must name a task, as merge:TSK-NNN")),
            "release" => Ok(Self::Release(value.to_string())),
            _ => Err(format!(
                "{text:?} has the unknown kind {kind:?}; use test:, merge: or release:"
            )),
        }
    }
}

impl fmt::Display for Proof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Work(work) => write!(f, "{work}"),
            Self::Test(target) => write!(f, "test:{target}"),
            Self::Merge(task) => write!(f, "merge:{task}"),
            Self::Release(tag) => write!(f, "release:{tag}"),
        }
    }
}

macro_rules! string_form {
    ($type:ty) => {
        impl Serialize for $type {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::parse(&text).map_err(serde::de::Error::custom)
            }
        }
    };
}
string_form!(WorkId);
string_form!(Proof);

/// `TSK-NNN` or `EPC-NNN` with at least three digits.
#[must_use]
pub fn is_record_id(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix)
        .is_some_and(|digits| digits.len() >= 3 && digits.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The seven states of the goal record form, for deliveries, conditions
/// and tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Done,
    InProgress,
    NeedsReview,
    ReadyToMerge,
    OnHold,
    ToDo,
    Unknown,
}

impl State {
    /// The words a person reads.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::InProgress => "In progress",
            Self::NeedsReview => "Needs review",
            Self::ReadyToMerge => "Ready to merge",
            Self::OnHold => "On hold",
            Self::ToDo => "To do",
            Self::Unknown => "Unknown",
        }
    }
}

/// A calculated value with its reasons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calculated<T> {
    pub value: T,
    pub reasons: Vec<Reason>,
}

/// A fixed key and a detail sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    pub key: ReasonKey,
    pub detail: String,
}

/// Why a fact is missing or a result is what it is. New keys are a format
/// change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonKey {
    NoGoalRecord,
    GoalRecordDamaged,
    NoRecordPriority,
    NotSupportedByVersion,
    NamesNotAllowed,
    NoBranch,
    BranchesDisagree,
    NoOwnCommits,
    MergeFound,
    /// The merge named for a task changes only records; the work reached
    /// main by a merge that names no task.
    RecordsMerge,
    NoMerge,
    ShallowHistory,
    NoApproval,
    ApprovalDisagrees,
    ApprovalNotHead,
    NoFullTest,
    FullTestNotHead,
    FullTestFailed,
    /// A review, run or fix whose time no source records.
    NoTime,
    SourceOld,
    HostNotRead,
    HostFailed,
    RecordComplete,
    RecordCancelled,
    RecordBlocked,
    Waiting,
    FinishedOnBranch,
    ProofUnknown,
    ProofNotDone,
    /// A standing delivery: ongoing, never done.
    Standing,
    /// A count whose file is missing, unreadable or has no source. An old
    /// count uses `SourceOld`.
    NoCount,
    /// Nothing that `CodeFlow` can check: the goal record names no question
    /// and answer event.
    NotChecked,
    /// A task record whose Closeout section holds no text.
    NoCloseout,
}

/// One refusal of the goal record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalError {
    pub key: GoalErrorKey,
    /// The condition, delivery or key it is about, or `record`.
    pub place: String,
    pub detail: String,
}

impl fmt::Display for GoalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.detail)
    }
}

/// The fixed refusal keys of `codeflow goal check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalErrorKey {
    /// The YAML does not parse, a key is written twice, or a value has the
    /// wrong type.
    Parse,
    /// An empty file or front matter without keys.
    EmptyRecord,
    /// Text below the front matter.
    TextAfterFrontMatter,
    /// A key that names a state or an approval, at any level.
    TypedState,
    /// Any other key this version does not know.
    UnknownField,
    DuplicateId,
    /// The same work id twice, in one delivery or in two.
    DuplicateScope,
    /// A task in one delivery whose epic is in another.
    TaskInTwoDeliveries,
    /// Empty `scope` and empty `proven_by` in a delivery that is not standing.
    EmptyScope,
    /// A standing delivery with a due date: it has no end, so no date.
    StandingWithDue,
    /// A count with a bad name, a name used twice in its delivery, a file
    /// path outside the repository, or an age limit outside 1 to 8760 hours.
    BadCount,
    /// A decision whose event is not `<source>:<item>/<event>`, whose two
    /// events are the same, whose time is not UTC, or that names a device.
    BadDecision,
    BadDate,
    MoveWithoutReason,
    BadProof,
    /// A scope item or proof task without a record.
    NoRecord,
    /// A scope record that carries `priority`, `target_date` or `due`.
    SaidTwice,
    /// The first due date differs from the version on `main`.
    FirstDateChanged,
    /// A recorded move was removed or rewritten against `main`.
    MoveChanged,
    /// An empty statement, outcome, condition text or id.
    EmptyText,
}
