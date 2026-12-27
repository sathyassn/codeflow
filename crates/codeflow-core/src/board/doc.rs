//! The `board/v1` document (`docs/architecture/work-boards.md`).
//!
//! The export serializes these types; `board check` deserializes them, and
//! every struct refuses unknown fields, so a document that carries a field
//! this version does not know (a typed state included) is refused. Field
//! order is irrelevant: the writer sorts keys (`canonical`).

use serde::{Deserialize, Serialize};

use super::model::{Calculated, Reason, State};

pub const SCHEMA: &str = "board/v1";

/// Where a fact can be seen (ADR point 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Repository,
    Host,
    ThisMachine,
}

/// A value read from a source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact<T> {
    pub value: Option<T>,
    pub source: Option<String>,
    pub visibility: Option<Visibility>,
    pub missing: Option<Reason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    pub schema: String,
    pub repository: Repository,
    pub sources: Vec<Source>,
    pub goal: Fact<GoalView>,
    pub epics: Vec<EpicView>,
    pub tasks: Vec<TaskView>,
    pub damaged_records: Vec<DamagedRecord>,
    /// Online only; offline `value` is null with `host_not_read`.
    pub main_test: Fact<HostedResult>,
    pub pull_requests: Fact<Vec<PullRequest>>,
    /// Counts the screens show; calculated from `tasks`.
    pub counts: Counts,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub commit: String,
    pub branch: Option<String>,
    pub commit_time: String,
    pub as_of: String,
    pub uncommitted_changes: bool,
    pub main: Fact<MainRef>,
    pub shallow: bool,
    pub codeflow_version: String,
    pub codeflow_source: String,
    pub mode: Mode,
    pub host: Option<HostRead>,
    pub people: Fact<PeoplePolicy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Offline,
    Online,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MainRef {
    #[serde(rename = "ref")]
    pub reference: String,
    pub commit: String,
    pub fetched_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostRead {
    pub host: String,
    pub repository: String,
    /// Clock time of the read; the only value outside the determinism claim.
    pub read_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeoplePolicy {
    pub names_allowed: bool,
    pub visibility: PeopleVisibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeopleVisibility {
    Public,
    Private,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub read: bool,
    pub visibility: Visibility,
    pub missing: Option<Reason>,
}

/// The goal with its calculated results. Its record fields come from
/// `model::GoalRecord`, written by the goal-record session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalView {
    pub statement: String,
    /// The merge on main that brought the version in force, read from Git.
    pub approval: Fact<GoalApproval>,
    /// The question and answer events the record names (goal-record
    /// session, point 10). `null` with `not_checked` when it names none.
    /// The export does not read the events.
    pub decision: Fact<DecisionView>,
    /// One line naming what the working tree changes against main, or None.
    pub proposal: Option<String>,
    pub finished_when: Vec<ConditionView>,
    pub deliveries: Vec<DeliveryView>,
    pub next_delivery: Calculated<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionView {
    /// `<source>:<item>/<event>`.
    pub question_event: String,
    /// `<source>:<item>/<event>`.
    pub answer_event: String,
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub answered_at: String,
}

/// Who brought the goal version in force, from Git; nobody types it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalApproval {
    /// The commit on main's first-parent history.
    pub commit: String,
    /// Committer time, RFC 3339 UTC.
    pub time: String,
    pub kind: ApprovalKind,
    /// From the subject.
    pub pr: Option<u64>,
    /// `None` until the people setting of TSK-1792 exists: the board holds
    /// no person's name before a project allows names.
    pub account: Option<String>,
    /// The Git blob of this version.
    pub record_blob: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    Merge,
    Squash,
    Direct,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionView {
    pub id: String,
    pub text: String,
    pub proven_by: Vec<ProofView>,
    pub state: Calculated<State>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofView {
    /// The proof as written in the record, such as `test:docs-portal`.
    pub proof: String,
    pub state: Calculated<State>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryView {
    pub id: String,
    pub outcome: String,
    pub priority: String,
    /// `None`: no due date decided yet.
    pub due: Option<DueView>,
    pub scope: Vec<String>,
    pub proven_by: Vec<ProofView>,
    /// A standing delivery is never done (goal-record session, point 8).
    pub standing: bool,
    /// The counts the delivery names (goal-record session, point 9). A
    /// count never makes a state.
    pub counts: Vec<CountView>,
    pub state: Calculated<State>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CountView {
    pub name: String,
    pub wanted: u64,
    /// The file that holds the number.
    pub file: String,
    /// Always written; 24 when the record gives none.
    pub max_age_hours: u32,
    pub trust: CountTrust,
    /// `null` with a reason when `trust` is `unknown`.
    pub now: Fact<CountReading>,
}

/// `measured`: this program counted the number itself; no count does that
/// yet. `reported`: the number comes from a count file, whatever source the
/// file names. `unknown`: no source, or the number is too old.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountTrust {
    Measured,
    Reported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CountReading {
    pub value: i64,
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub at: String,
    /// The command that gave the number.
    pub by_command: Option<String>,
    /// Or the file it was read from. A person's name is never written
    /// (TSK-1792).
    pub by_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DueView {
    pub first: String,
    pub current: String,
    pub moves: Vec<DueMoveView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DueMoveView {
    pub to: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpicView {
    pub id: String,
    pub title: String,
    pub record_status: Fact<String>,
    pub blockers: Fact<Vec<String>>,
    pub people: Fact<Vec<String>>,
    pub priority: Fact<String>,
    pub target_date: Fact<String>,
    pub tasks: Vec<String>,
    pub state: Calculated<State>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskView {
    pub id: String,
    pub title: String,
    pub epic: Option<String>,
    pub record_status: Fact<String>,
    /// `null` for a closed task.
    pub readiness: Calculated<Option<String>>,
    pub blockers: Fact<Vec<String>>,
    pub depends_on: Vec<String>,
    pub people: Fact<Vec<String>>,
    pub priority: Fact<String>,
    pub facts: TaskFactsView,
    pub on_main: Calculated<OnMainValue>,
    pub ready_to_merge: Calculated<YesNo>,
    pub not_proven: bool,
    /// `null` for a cancelled task.
    pub state: Option<Calculated<State>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnMainValue {
    Proven,
    NotFound,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YesNo {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFactsView {
    pub branch_head: Fact<BranchHead>,
    /// The first line of the message of the branch head commit; `null`
    /// with `no_branch` when there is no branch.
    pub subject: Fact<String>,
    /// The text under the record's Closeout heading, without its HTML
    /// comment; `null` with `no_closeout` when nothing is written there.
    pub closeout: Fact<String>,
    /// The text facts (`subject`, `closeout`) of which a part was replaced
    /// by `[left out]`: an absolute path in a person's folder, or a word or
    /// line the secret check refuses (`board::shareable_text`).
    pub left_out: Vec<String>,
    pub merge_on_main: Fact<super::merge::MergeOnMain>,
    pub approved_commit: Fact<Approval>,
    pub last_full_test: Fact<TestRun>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchHead {
    #[serde(rename = "ref")]
    pub reference: String,
    pub commit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovedBy {
    Record,
    HostReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub commit: String,
    pub by: ApprovedBy,
    /// When the review was given, UTC. A host review: its submit time. A
    /// review in the record: the committer time of the oldest commit on
    /// the branch whose record names this reviewed commit. Else `null`
    /// with `no_time`.
    pub time: Fact<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    LocalFull,
    HostedCi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestResult {
    Passed,
    Failed,
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRun {
    pub commit: String,
    pub kind: TestKind,
    pub result: TestResult,
    pub run: String,
    /// When the run ended, UTC. Hosted checks: the newest completion time
    /// the host gives for the head's checks. A local run: the time its
    /// `run.json` was written on this machine, since the record holds no
    /// time of its own; `null` with `no_time` when that cannot be read. A
    /// run more than 24 hours before `as_of` does not make a task ready.
    pub time: Fact<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedResult {
    pub commit: String,
    pub result: TestResult,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PullRequest {
    pub number: u64,
    pub head_branch: String,
    pub head_commit: String,
    pub draft: bool,
    pub task: Option<String>,
    /// When the newest commit that is not a merge came into the pull
    /// request, from the host's push record, UTC; never before the pull
    /// request was opened. `null` with `no_time` when the host gives no
    /// push time for that commit. A commit's own time is never used: it
    /// can be older than the push.
    pub last_fix_at: Fact<String>,
    /// The four fields below are not read by this version: each is `null`
    /// with `not_supported_by_version`. The host reads for them come with
    /// TSK-1831. The branch the pull request goes into.
    pub base_branch: Fact<String>,
    /// Whether the host can merge the pull request.
    pub mergeable: Fact<YesNo>,
    /// The result of the required checks at the head commit.
    pub required_checks: Fact<TestResult>,
    /// The commit the newest approving review names.
    pub approved_commit: Fact<String>,
}

/// The fixed reason of a pull request field that comes with TSK-1831.
pub const LATER_FIELD: &str = "this version does not read it; it comes with TSK-1831";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamagedRecord {
    pub path: String,
    pub error: String,
}

/// The counts a screen shows first. Calculated from `tasks`; `board check`
/// recomputes them and refuses a mismatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub tasks: usize,
    pub done: usize,
    /// Complete in the record, no merge found on `main`, history read in full.
    pub not_proven: usize,
    pub unknown: usize,
}

/// Rebuild every object with its keys in byte order. `codeflow-core`
/// enables `serde_json/preserve_order`, so a `Value` map keeps insertion
/// order and the keys must be sorted here, never assumed.
#[must_use]
pub fn sorted(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            serde_json::Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sorted).collect())
        }
        other => other,
    }
}

/// The canonical form: the document without `digest`, keys sorted by byte
/// order, no white space, written by `serde_json`.
///
/// # Errors
/// Only when the value cannot be serialized.
pub fn canonical(board: &Board) -> Result<Vec<u8>, serde_json::Error> {
    let mut value = serde_json::to_value(board)?;
    if let Some(map) = value.as_object_mut() {
        map.remove("digest");
    }
    serde_json::to_vec(&sorted(value))
}

/// `sha256:` and the hex SHA-256 of the canonical form.
///
/// # Errors
/// Only when the value cannot be serialized.
pub fn digest(board: &Board) -> Result<String, serde_json::Error> {
    use sha2::{Digest, Sha256};
    let bytes = canonical(board)?;
    let hash = Sha256::digest(&bytes);
    Ok(format!("sha256:{}", crate::board::hex(&hash)))
}

/// The file: the document with its digest, pretty-printed with sorted keys
/// and a final newline.
///
/// # Errors
/// Only when the value cannot be serialized.
pub fn to_file_bytes(board: &Board) -> Result<Vec<u8>, serde_json::Error> {
    let value = sorted(serde_json::to_value(board)?);
    let mut bytes = serde_json::to_vec_pretty(&value)?;
    bytes.push(b'\n');
    Ok(bytes)
}
