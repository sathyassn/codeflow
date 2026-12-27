//! Calculate states from facts (ADR-NNNN points 3, 5 and 7).
//!
//! Every function here is pure: it takes facts the export read and returns
//! a value with its reasons. Nothing here reads a file, Git or the host, so
//! each rule is tested without a repository. The types it returns are the
//! shared ones in `board::model` (`target/unit/types.md`).

use std::collections::BTreeMap;

use super::merge::Lookup;
use super::model::{Calculated, Delivery, Proof, Reason, ReasonKey, State, WorkId};

/// What the record of a task says, as text the export does not trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordStatus {
    Todo,
    Blocked,
    /// An open task whose record says `in_progress`. The state does not
    /// take it: the task is calculated as an open task, like `todo`.
    InProgress,
    Complete,
    Cancelled,
}

/// A passed or failed full test run of one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullTest {
    pub commit: String,
    pub passed: bool,
    /// When the run ended, epoch seconds; `None` when no source gives it.
    pub at: Option<i64>,
}

/// The age at which evidence is old (ADR-NNNN point 2): 24 hours.
pub const EVIDENCE_LIMIT_SECS: i64 = 24 * 60 * 60;

/// Why evidence given at `at` does not count at `as_of`: it has no time,
/// it is from after `as_of`, or it is more than 24 hours older than
/// `as_of`. `None` when it counts. A board describes the state at `as_of`,
/// so evidence from later is no proof of that state.
fn too_old(what: &str, at: Option<i64>, as_of: Option<i64>) -> Option<String> {
    match (at, as_of) {
        (None, _) => Some(format!("{what} has no time, so its age is not known")),
        (Some(_), None) => Some(format!("{what}: as_of is not a time")),
        (Some(at), Some(now)) if at > now => Some(format!(
            "{what} is from {}, after as_of {}; evidence from after the board's time does not count",
            crate::registry::rfc3339_from_epoch_secs(u64::try_from(at).unwrap_or_default()),
            crate::registry::rfc3339_from_epoch_secs(u64::try_from(now).unwrap_or_default()),
        )),
        (Some(at), Some(now)) if now.saturating_sub(at) > EVIDENCE_LIMIT_SECS => Some(format!(
            "{what} is from {}, more than 24 hours before as_of {}",
            crate::registry::rfc3339_from_epoch_secs(u64::try_from(at).unwrap_or_default()),
            crate::registry::rfc3339_from_epoch_secs(u64::try_from(now).unwrap_or_default()),
        )),
        (Some(_), Some(_)) => None,
    }
}

/// Why evidence given at `at` cannot count against the task at `as_of`
/// either: it is dated after `as_of`, or it is not known to be at or before
/// it. Green or red, such evidence never decides.
fn not_before_as_of(what: &str, at: Option<i64>, as_of: Option<i64>) -> Option<String> {
    match (at, as_of) {
        (Some(at), Some(now)) if at <= now => None,
        _ => too_old(what, at, as_of),
    }
}

/// The facts of one task that the rules read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFacts {
    pub id: String,
    pub epic: Option<String>,
    pub record: RecordStatus,
    /// The record's status as the branch head holds it, when a head exists.
    pub record_at_head: Option<RecordStatus>,
    /// `Ok(None)`: no branch. `Err`: branches disagree or cannot be read.
    pub branch_head: Result<Option<String>, String>,
    /// The commits a review or test may name and still cover the head: the
    /// head, and each ancestor reached through single-parent commits that
    /// change only this task's record (the closeout that records the
    /// review sits on top of the reviewed commit).
    pub head_equivalents: Vec<String>,
    /// The branch has commits that are not on the first-parent history of
    /// `main`.
    pub own_commits: bool,
    pub merge: Lookup,
    /// `Ok(None)`: no approval recorded. `Err`: sources disagree.
    pub approved: Result<Option<String>, String>,
    /// When the approval was given, epoch seconds, when a source says.
    pub approved_at: Option<i64>,
    /// The time evidence ages against, epoch seconds: `--as-of`, else the
    /// time of the look at the host, else the commit time read.
    pub as_of: Option<i64>,
    /// `Ok(None)`: no full run of a task commit readable here.
    pub full_test: Result<Option<FullTest>, String>,
    /// Readiness of an open task: `waiting` or `blocked` set this.
    pub readiness_holds: bool,
    /// Why readiness was not read; then `readiness_holds` is not known.
    pub readiness_unread: Option<String>,
}

/// A task record that could not be read. Its epic is known only when its
/// path names one (`epics/<id>/tasks/`); else it may belong to any epic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadTask {
    pub path: String,
    pub epic: Option<String>,
}

/// The other facts proofs may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub tasks: BTreeMap<String, TaskFacts>,
    /// Task ids of each epic, from the records.
    pub epics: BTreeMap<String, Vec<String>>,
    /// Task records that could not be read.
    pub unread_tasks: Vec<UnreadTask>,
    /// Test target results of the newest full run of the `main` commit
    /// read. `Err` names why no run is readable.
    pub main_tests: Result<BTreeMap<String, bool>, String>,
    /// Tags that point to a commit on `main`. `Err` when tags are unread.
    pub releases: Result<Vec<String>, String>,
}

impl Default for Facts {
    /// No tasks, and tests and tags not read: a proof that needs them is
    /// unknown.
    fn default() -> Self {
        Self {
            tasks: BTreeMap::new(),
            epics: BTreeMap::new(),
            unread_tasks: Vec::new(),
            main_tests: Err("no test run was read".to_string()),
            releases: Err("no tags were read".to_string()),
        }
    }
}

fn reason(key: ReasonKey, detail: impl Into<String>) -> Reason {
    Reason {
        key,
        detail: detail.into(),
    }
}

fn calculated(value: State, reasons: Vec<Reason>) -> Calculated<State> {
    Calculated { value, reasons }
}

/// `on_main` of a task: proven, not found, or unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnMain {
    Proven,
    NotFound,
    Unknown,
}

#[must_use]
pub fn on_main(task: &TaskFacts) -> OnMain {
    match task.merge {
        Lookup::Found(_) => OnMain::Proven,
        Lookup::NotFound | Lookup::NotProven { .. } => OnMain::NotFound,
        Lookup::Unknown(_) => OnMain::Unknown,
    }
}

/// `not_proven`: the record says complete and the history, read in full,
/// shows no merge.
#[must_use]
pub fn not_proven(task: &TaskFacts) -> bool {
    task.record == RecordStatus::Complete && on_main(task) == OnMain::NotFound
}

/// `ready_to_merge`: `Some(true)` yes, `Some(false)` no, `None` unknown.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn ready_to_merge(task: &TaskFacts) -> (Option<bool>, Vec<Reason>) {
    let mut reasons = Vec::new();
    let mut unknown = false;
    if on_main(task) == OnMain::Proven {
        return (
            Some(false),
            vec![reason(ReasonKey::MergeFound, "the task is on main")],
        );
    }
    let head = match &task.branch_head {
        Ok(Some(head)) => head.clone(),
        Ok(None) => {
            return (
                Some(false),
                vec![reason(ReasonKey::NoBranch, "no branch head")],
            )
        }
        Err(why) => return (None, vec![reason(ReasonKey::BranchesDisagree, why.clone())]),
    };
    if !task.own_commits {
        return (
            Some(false),
            vec![reason(
                ReasonKey::NoOwnCommits,
                "the branch has no commits of its own",
            )],
        );
    }
    let covers = |commit: &str| commit == head || task.head_equivalents.iter().any(|c| c == commit);
    let mut known_no = false;
    match &task.approved {
        Ok(Some(commit)) if covers(commit) => {
            if let Some(why) = too_old(
                &format!("the approval of {commit}"),
                task.approved_at,
                task.as_of,
            ) {
                unknown = true;
                reasons.push(reason(ReasonKey::SourceOld, why));
            }
        }
        Ok(Some(commit)) => {
            if let Some(why) = not_before_as_of(
                &format!("the approval of {commit}"),
                task.approved_at,
                task.as_of,
            ) {
                unknown = true;
                reasons.push(reason(ReasonKey::SourceOld, why));
            } else {
                known_no = true;
                reasons.push(reason(
                    ReasonKey::ApprovalNotHead,
                    format!("approved {commit}, branch head {head}"),
                ));
            }
        }
        Ok(None) => {
            known_no = true;
            reasons.push(reason(ReasonKey::NoApproval, "no approved commit"));
        }
        Err(why) => {
            unknown = true;
            reasons.push(reason(ReasonKey::ApprovalDisagrees, why.clone()));
        }
    }
    match &task.full_test {
        Ok(Some(run)) if covers(&run.commit) && run.passed => {
            if let Some(why) = too_old(
                &format!("the full test of {}", run.commit),
                run.at,
                task.as_of,
            ) {
                unknown = true;
                reasons.push(reason(ReasonKey::SourceOld, why));
            }
        }
        // A red run, or one of another commit, counts only when it is
        // known to be at or before as_of.
        Ok(Some(run)) => {
            if let Some(why) = not_before_as_of(
                &format!("the full test of {}", run.commit),
                run.at,
                task.as_of,
            ) {
                unknown = true;
                reasons.push(reason(ReasonKey::SourceOld, why));
            } else if covers(&run.commit) {
                known_no = true;
                reasons.push(reason(
                    ReasonKey::FullTestFailed,
                    format!("full test of {head} failed"),
                ));
            } else {
                known_no = true;
                reasons.push(reason(
                    ReasonKey::FullTestNotHead,
                    format!("full test ran on {}, branch head {head}", run.commit),
                ));
            }
        }
        Ok(None) => {
            known_no = true;
            reasons.push(reason(
                ReasonKey::NoFullTest,
                "no full test run of the branch head",
            ));
        }
        Err(why) => {
            unknown = true;
            reasons.push(reason(ReasonKey::SourceOld, why.clone()));
        }
    }
    // With the history of main not read in full the task may be on main
    // already, so a yes is not known. A known no stays no: it holds either
    // way.
    if let Lookup::Unknown(why) = &task.merge {
        if !known_no {
            unknown = true;
            reasons.push(reason(ReasonKey::ShallowHistory, why.clone()));
        }
    }
    if known_no {
        (Some(false), reasons)
    } else if unknown {
        (None, reasons)
    } else {
        (Some(true), reasons)
    }
}

/// The state of one task (types.md "Task state"). `None` for a cancelled
/// task, which every result leaves out.
#[must_use]
pub fn task_state(task: &TaskFacts) -> Option<Calculated<State>> {
    if task.record == RecordStatus::Cancelled {
        return None;
    }
    let state = match (&task.merge, task.record) {
        (Lookup::Found(found), _) => calculated(
            State::Done,
            vec![reason(
                ReasonKey::MergeFound,
                format!("{} at {}", found.found_by.as_str(), found.commit),
            )],
        ),
        (Lookup::Unknown(why), _) => calculated(
            State::Unknown,
            vec![reason(ReasonKey::ShallowHistory, why.clone())],
        ),
        (Lookup::NotProven { key, detail }, RecordStatus::Complete) => calculated(
            State::ToDo,
            vec![
                reason(ReasonKey::RecordComplete, "the record says complete"),
                reason(*key, detail.clone()),
            ],
        ),
        (Lookup::NotFound, RecordStatus::Complete) => calculated(
            State::ToDo,
            vec![
                reason(ReasonKey::RecordComplete, "the record says complete"),
                reason(
                    ReasonKey::NoMerge,
                    "no merge on main names the task by any rule",
                ),
            ],
        ),
        // A match that proves no work counts as no match for an open task.
        (Lookup::NotFound | Lookup::NotProven { .. }, RecordStatus::Blocked) => calculated(
            State::OnHold,
            vec![reason(ReasonKey::RecordBlocked, "the record says blocked")],
        ),
        (Lookup::NotFound | Lookup::NotProven { .. }, _) => open_task_state(task),
    };
    Some(state)
}

fn open_task_state(task: &TaskFacts) -> Calculated<State> {
    let (ready, mut reasons) = ready_to_merge(task);
    if ready == Some(true) {
        return calculated(State::ReadyToMerge, reasons);
    }
    let has_branch = matches!(task.branch_head, Ok(Some(_))) && task.own_commits;
    if has_branch && task.record_at_head == Some(RecordStatus::Complete) {
        let unrecorded = reasons.iter().any(|r| {
            matches!(
                r.key,
                ReasonKey::NoApproval
                    | ReasonKey::ApprovalNotHead
                    | ReasonKey::NoFullTest
                    | ReasonKey::FullTestNotHead
            )
        });
        if unrecorded {
            reasons.insert(
                0,
                reason(
                    ReasonKey::FinishedOnBranch,
                    "the record at the branch head says complete",
                ),
            );
            return calculated(State::NeedsReview, reasons);
        }
    }
    if ready.is_none() {
        return calculated(State::Unknown, reasons);
    }
    if has_branch {
        return calculated(State::InProgress, reasons);
    }
    // Without readiness, on hold and to do cannot be told apart.
    if let Some(why) = &task.readiness_unread {
        return calculated(
            State::Unknown,
            vec![reason(ReasonKey::SourceOld, why.clone())],
        );
    }
    if task.readiness_holds {
        return calculated(
            State::OnHold,
            vec![reason(ReasonKey::Waiting, "readiness holds the task")],
        );
    }
    calculated(State::ToDo, reasons)
}

/// How far a state is from done; used to pick "the least advanced".
fn rank(state: State) -> u8 {
    match state {
        State::ToDo => 0,
        State::OnHold => 1,
        State::InProgress => 2,
        State::NeedsReview => 3,
        State::ReadyToMerge => 4,
        State::Done => 5,
        State::Unknown => 6,
    }
}

/// Combine states: Done when all are Done; the least advanced known state
/// when any is not Done; Unknown when one is Unknown and none is known not
/// done; Unknown with `ProofUnknown` for an empty list.
#[must_use]
// Takes the list by value: `goal.rs` builds it for this call alone.
#[allow(clippy::needless_pass_by_value)]
pub fn combine(parts: Vec<(String, Calculated<State>)>) -> Calculated<State> {
    if parts.is_empty() {
        return calculated(
            State::Unknown,
            vec![reason(ReasonKey::ProofUnknown, "no proof named")],
        );
    }
    let least = parts
        .iter()
        .filter(|(_, c)| !matches!(c.value, State::Done | State::Unknown))
        .min_by_key(|(_, c)| rank(c.value));
    let reasons_for = |pick: &dyn Fn(State) -> bool, key: ReasonKey| {
        parts
            .iter()
            .filter(|(_, c)| pick(c.value))
            .map(|(id, c)| reason(key, format!("{id} is {}", c.value.words())))
            .collect::<Vec<_>>()
    };
    if let Some((_, c)) = least {
        let value = c.value;
        return calculated(
            value,
            reasons_for(
                &|s| !matches!(s, State::Done | State::Unknown),
                ReasonKey::ProofNotDone,
            ),
        );
    }
    if parts.iter().any(|(_, c)| c.value == State::Unknown) {
        return calculated(
            State::Unknown,
            reasons_for(&|s| s == State::Unknown, ReasonKey::ProofUnknown),
        );
    }
    calculated(State::Done, Vec::new())
}

/// The state of epic `id` from its member tasks `ids`. A member without
/// readable facts is unknown. An epic is never done while a task record
/// that may belong to it cannot be read: then it is unknown.
#[must_use]
pub fn epic_state(id: &str, ids: &[String], facts: &Facts) -> Calculated<State> {
    let parts = ids
        .iter()
        .filter_map(|t| match facts.tasks.get(t) {
            Some(task) => task_state(task).map(|s| (t.clone(), s)),
            None => Some((
                t.clone(),
                calculated(
                    State::Unknown,
                    vec![reason(
                        ReasonKey::ProofUnknown,
                        format!("{t} cannot be read"),
                    )],
                ),
            )),
        })
        .collect();
    let combined = combine(parts);
    let unread: Vec<Reason> = facts
        .unread_tasks
        .iter()
        .filter_map(|task| match task.epic.as_deref() {
            Some(epic) if epic == id => Some(reason(
                ReasonKey::ProofUnknown,
                format!("{} belongs to {id} and cannot be read", task.path),
            )),
            Some(_) => None,
            None => Some(reason(
                ReasonKey::ProofUnknown,
                format!(
                    "{} cannot be read, so whether it belongs to {id} is not known",
                    task.path
                ),
            )),
        })
        .collect();
    if combined.value == State::Done && !unread.is_empty() {
        return calculated(State::Unknown, unread);
    }
    combined
}

/// THE function both sessions rely on: the state of one proof.
#[must_use]
pub fn proof_state(proof: &Proof, facts: &Facts) -> Calculated<State> {
    match proof {
        Proof::Work(WorkId::Task(id)) | Proof::Merge(id) => match facts.tasks.get(id) {
            None => calculated(
                State::Unknown,
                vec![reason(
                    ReasonKey::ProofUnknown,
                    format!("{id} has no record"),
                )],
            ),
            Some(task) if matches!(proof, Proof::Merge(_)) => match on_main(task) {
                OnMain::Proven => calculated(State::Done, Vec::new()),
                OnMain::NotFound => calculated(
                    State::ToDo,
                    vec![reason(
                        ReasonKey::NoMerge,
                        format!("no merge of {id} on main"),
                    )],
                ),
                OnMain::Unknown => calculated(
                    State::Unknown,
                    vec![reason(
                        ReasonKey::ShallowHistory,
                        "history of main not read in full".to_string(),
                    )],
                ),
            },
            Some(task) => task_state(task).unwrap_or_else(|| {
                calculated(
                    State::Unknown,
                    vec![reason(
                        ReasonKey::RecordCancelled,
                        format!("{id} is cancelled"),
                    )],
                )
            }),
        },
        Proof::Work(WorkId::Epic(id)) => {
            let Some(ids) = facts.epics.get(id) else {
                return calculated(
                    State::Unknown,
                    vec![reason(
                        ReasonKey::ProofUnknown,
                        format!("{id} has no record"),
                    )],
                );
            };
            epic_state(id, ids, facts)
        }
        Proof::Test(target) => match &facts.main_tests {
            Err(why) => calculated(
                State::Unknown,
                vec![reason(ReasonKey::NoFullTest, why.clone())],
            ),
            Ok(results) => match results.get(target) {
                Some(true) => calculated(State::Done, Vec::new()),
                Some(false) => calculated(
                    State::InProgress,
                    vec![reason(
                        ReasonKey::FullTestFailed,
                        format!("{target} failed on main"),
                    )],
                ),
                None => calculated(
                    State::Unknown,
                    vec![reason(
                        ReasonKey::NoFullTest,
                        format!("the full run of main has no {target}"),
                    )],
                ),
            },
        },
        Proof::Release(tag) => match &facts.releases {
            Err(why) => calculated(
                State::Unknown,
                vec![reason(ReasonKey::ProofUnknown, why.clone())],
            ),
            Ok(tags) if tags.contains(tag) => calculated(State::Done, Vec::new()),
            Ok(_) => calculated(
                State::ToDo,
                vec![reason(
                    ReasonKey::ProofNotDone,
                    format!("no tag {tag} on main"),
                )],
            ),
        },
    }
}

/// The state of a delivery: its proofs, or its scope when it names none.
#[must_use]
pub fn delivery_state(delivery: &Delivery, facts: &Facts) -> Calculated<State> {
    let proofs: Vec<Proof> = if delivery.proven_by.is_empty() {
        delivery.scope.iter().cloned().map(Proof::Work).collect()
    } else {
        delivery.proven_by.clone()
    };
    combine(
        proofs
            .iter()
            .map(|p| (format!("{p:?}"), proof_state(p, facts)))
            .collect(),
    )
}

/// The sort key of a delivery: priority, dated before undated, earliest
/// current due date, id.
fn order_key(delivery: &Delivery) -> (super::model::Priority, bool, &str, &str) {
    (
        delivery.priority,
        delivery.due.is_none(),
        delivery.due.as_ref().map_or("", |due| due.current()),
        delivery.id.as_str(),
    )
}

/// The next delivery: the first not Done by `order_key`. An Unknown that
/// sorts first is returned, never skipped.
#[must_use]
pub fn next_delivery(deliveries: &[Delivery], facts: &Facts) -> Calculated<Option<String>> {
    let mut order: Vec<&Delivery> = deliveries.iter().collect();
    order.sort_by(|a, b| order_key(a).cmp(&order_key(b)));
    for delivery in order {
        let state = delivery_state(delivery, facts);
        match state.value {
            State::Done => {}
            State::Unknown => {
                return Calculated {
                    value: Some(delivery.id.clone()),
                    reasons: vec![reason(
                        ReasonKey::ProofUnknown,
                        format!("{} is unknown and sorts first", delivery.id),
                    )],
                }
            }
            other => {
                return Calculated {
                    value: Some(delivery.id.clone()),
                    reasons: vec![reason(
                        ReasonKey::ProofNotDone,
                        format!("{} is the first not done ({other:?})", delivery.id),
                    )],
                }
            }
        }
    }
    Calculated {
        value: None,
        reasons: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::merge::{FoundBy, MergeOnMain};

    /// 2026-12-26T00:00:00Z, the time the tests judge age against.
    const NOW: i64 = 1_798_243_200;

    fn open(id: &str) -> TaskFacts {
        TaskFacts {
            id: id.to_string(),
            epic: Some("EPC-001".to_string()),
            record: RecordStatus::Todo,
            record_at_head: None,
            branch_head: Ok(None),
            head_equivalents: Vec::new(),
            own_commits: false,
            merge: Lookup::NotFound,
            approved: Ok(None),
            approved_at: Some(NOW),
            as_of: Some(NOW),
            full_test: Ok(None),
            readiness_holds: false,
            readiness_unread: None,
        }
    }

    #[test]
    fn an_epic_with_a_member_that_cannot_be_read_is_unknown_never_done() {
        let mut done = open("TSK-5");
        done.record = RecordStatus::Complete;
        done.merge = found();
        let mut facts = Facts::default();
        facts.tasks.insert("TSK-5".to_string(), done);
        let ids = vec!["TSK-5".to_string()];
        assert_eq!(epic_state("EPC-001", &ids, &facts).value, State::Done);
        // a record of another epic does not touch EPC-001
        facts.unread_tasks.push(UnreadTask {
            path: "project-management/epics/EPC-002/tasks/TSK-6.md".to_string(),
            epic: Some("EPC-002".to_string()),
        });
        assert_eq!(epic_state("EPC-001", &ids, &facts).value, State::Done);
        // a record whose epic is not known may belong to EPC-001
        facts.unread_tasks.push(UnreadTask {
            path: "project-management/tasks/TSK-7.md".to_string(),
            epic: None,
        });
        let state = epic_state("EPC-001", &ids, &facts);
        assert_eq!(state.value, State::Unknown);
        assert!(state.reasons[0].detail.contains("TSK-7.md"), "{state:?}");
        facts.epics.insert("EPC-001".to_string(), ids.clone());
        let proof = Proof::Work(WorkId::Epic("EPC-001".to_string()));
        assert_eq!(proof_state(&proof, &facts).value, State::Unknown);
    }

    #[test]
    fn a_match_that_proves_no_work_is_not_proven_with_its_reason() {
        let mut task = open("TSK-1736");
        task.record = RecordStatus::Complete;
        task.merge = Lookup::NotProven {
            key: ReasonKey::RecordsMerge,
            detail: "reviewed_commit at 1d6eb62 changes only files under project-management/"
                .to_string(),
        };
        assert!(not_proven(&task));
        assert_eq!(on_main(&task), OnMain::NotFound);
        let state = task_state(&task).unwrap();
        assert_eq!(state.value, State::ToDo);
        let keys: Vec<_> = state.reasons.iter().map(|r| r.key).collect();
        assert_eq!(keys, [ReasonKey::RecordComplete, ReasonKey::RecordsMerge]);
    }

    fn found() -> Lookup {
        Lookup::Found(MergeOnMain {
            commit: "c".repeat(40),
            time: "2026-12-20T21:44:59Z".to_string(),
            found_by: FoundBy::SquashSubject,
            pr: Some(1030),
            witness: None,
        })
    }

    #[test]
    fn complete_in_the_record_without_a_merge_is_not_proven() {
        let mut task = open("TSK-1");
        task.record = RecordStatus::Complete;
        assert!(not_proven(&task));
        assert_eq!(task_state(&task).unwrap().value, State::ToDo);
        task.merge = found();
        assert!(!not_proven(&task));
        assert_eq!(task_state(&task).unwrap().value, State::Done);
    }

    #[test]
    fn a_shallow_history_gives_unknown_never_not_proven() {
        let mut task = open("TSK-1");
        task.record = RecordStatus::Complete;
        task.merge = Lookup::Unknown("this clone is shallow at abc".to_string());
        assert!(!not_proven(&task));
        assert_eq!(task_state(&task).unwrap().value, State::Unknown);
    }

    fn on_branch(head: &str) -> TaskFacts {
        let mut task = open("TSK-2");
        task.branch_head = Ok(Some(head.to_string()));
        task.own_commits = true;
        task.head_equivalents = vec![head.to_string()];
        task
    }

    #[test]
    fn a_branch_that_moved_after_the_review_is_not_ready() {
        let mut task = on_branch("bbbb");
        task.approved = Ok(Some("aaaa".to_string()));
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, Some(false));
        assert_eq!(reasons[0].key, ReasonKey::ApprovalNotHead);
    }

    #[test]
    fn a_full_test_on_another_commit_than_the_head_is_not_ready() {
        let mut task = on_branch("bbbb");
        task.approved = Ok(Some("bbbb".to_string()));
        task.full_test = Ok(Some(FullTest {
            commit: "aaaa".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, Some(false));
        assert_eq!(reasons[0].key, ReasonKey::FullTestNotHead);
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        assert_eq!(task_state(&task).unwrap().value, State::ReadyToMerge);
    }

    #[test]
    fn a_review_of_the_commit_under_the_closeout_covers_the_head() {
        let mut task = on_branch("cccc");
        // cccc changes only the task's record on top of bbbb
        task.head_equivalents = vec!["cccc".to_string(), "bbbb".to_string()];
        task.approved = Ok(Some("bbbb".to_string()));
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        assert_eq!(ready_to_merge(&task).0, Some(true));
        assert_eq!(task_state(&task).unwrap().value, State::ReadyToMerge);
    }

    #[test]
    fn an_approval_or_test_older_than_24_hours_gives_unknown() {
        let mut task = on_branch("bbbb");
        task.approved = Ok(Some("bbbb".to_string()));
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW - EVIDENCE_LIMIT_SECS),
        }));
        assert_eq!(
            ready_to_merge(&task).0,
            Some(true),
            "exactly 24 hours counts"
        );
        task.approved_at = Some(NOW - EVIDENCE_LIMIT_SECS - 1);
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, None);
        assert!(reasons
            .iter()
            .any(|r| r.key == ReasonKey::SourceOld && r.detail.contains("approval")));
        task.approved_at = Some(NOW);
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: None,
        }));
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, None);
        assert!(reasons
            .iter()
            .any(|r| r.key == ReasonKey::SourceOld && r.detail.contains("no time")));
        assert_eq!(task_state(&task).unwrap().value, State::Unknown);
    }

    #[test]
    fn a_red_run_or_another_approval_after_as_of_does_not_count_either() {
        let mut task = on_branch("bbbb");
        task.approved = Ok(Some("bbbb".to_string()));
        let red = |at| {
            Ok(Some(FullTest {
                commit: "bbbb".to_string(),
                passed: false,
                at,
            }))
        };
        task.full_test = red(Some(NOW));
        assert_eq!(
            ready_to_merge(&task).0,
            Some(false),
            "a red run at as_of counts"
        );
        for at in [Some(NOW + 1), None] {
            task.full_test = red(at);
            let (ready, reasons) = ready_to_merge(&task);
            assert_eq!(ready, None, "{at:?}");
            assert!(reasons.iter().any(|r| r.key == ReasonKey::SourceOld));
            assert!(!reasons.iter().any(|r| r.key == ReasonKey::FullTestFailed));
        }
        // A run of another commit, and an approval of another commit, after
        // as_of.
        task.full_test = Ok(Some(FullTest {
            commit: "aaaa".to_string(),
            passed: true,
            at: Some(NOW + 1),
        }));
        assert_eq!(ready_to_merge(&task).0, None);
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        task.approved = Ok(Some("aaaa".to_string()));
        task.approved_at = Some(NOW + 1);
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, None);
        assert!(!reasons.iter().any(|r| r.key == ReasonKey::ApprovalNotHead));
    }

    #[test]
    fn evidence_from_after_as_of_gives_unknown() {
        let mut task = on_branch("bbbb");
        task.approved = Ok(Some("bbbb".to_string()));
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        assert_eq!(ready_to_merge(&task).0, Some(true), "at as_of counts");
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW + 1),
        }));
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, None);
        assert!(reasons
            .iter()
            .any(|r| r.key == ReasonKey::SourceOld && r.detail.contains("after as_of")));
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        task.approved_at = Some(NOW + 1);
        assert_eq!(ready_to_merge(&task).0, None);
        assert_eq!(task_state(&task).unwrap().value, State::Unknown);
    }

    #[test]
    fn with_an_incomplete_history_ready_to_merge_is_unknown() {
        let mut task = on_branch("bbbb");
        task.approved = Ok(Some("bbbb".to_string()));
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        task.merge = Lookup::Unknown("this clone is shallow at abc".to_string());
        let (ready, reasons) = ready_to_merge(&task);
        assert_eq!(ready, None);
        assert!(reasons.iter().any(|r| r.key == ReasonKey::ShallowHistory));
        assert_eq!(task_state(&task).unwrap().value, State::Unknown);
        // a known no stays no
        task.approved = Ok(None);
        assert_eq!(ready_to_merge(&task).0, Some(false));
    }

    #[test]
    fn finished_on_a_branch_without_a_recorded_review_needs_review() {
        let mut task = on_branch("bbbb");
        task.record_at_head = Some(RecordStatus::Complete);
        assert_eq!(task_state(&task).unwrap().value, State::NeedsReview);
        task.record_at_head = Some(RecordStatus::Todo);
        assert_eq!(task_state(&task).unwrap().value, State::InProgress);
    }

    #[test]
    fn a_branch_with_no_commits_of_its_own_is_not_in_progress() {
        let mut task = open("TSK-3");
        task.branch_head = Ok(Some("main-tip".to_string()));
        assert_eq!(task_state(&task).unwrap().value, State::ToDo);
    }

    #[test]
    fn an_unreadable_host_gives_unknown_not_no() {
        let mut task = on_branch("bbbb");
        task.approved = Err("host not read".to_string());
        task.full_test = Ok(Some(FullTest {
            commit: "bbbb".to_string(),
            passed: true,
            at: Some(NOW),
        }));
        assert_eq!(ready_to_merge(&task).0, None);
    }

    #[test]
    fn an_epic_is_its_least_advanced_task() {
        let mut facts = Facts::default();
        let mut done = open("TSK-1");
        done.merge = found();
        let doing = on_branch("bbbb");
        facts.tasks.insert("TSK-1".into(), done);
        facts.tasks.insert("TSK-2".into(), doing);
        facts
            .epics
            .insert("EPC-001".into(), vec!["TSK-1".into(), "TSK-2".into()]);
        let state = proof_state(&Proof::Work(WorkId::Epic("EPC-001".into())), &facts);
        assert_eq!(state.value, State::InProgress);
    }
}
