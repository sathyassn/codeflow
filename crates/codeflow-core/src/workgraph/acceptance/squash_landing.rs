//! A squashed landing carries a review (TSK-1859, squash part).
//!
//! A host that merges a request as one squashed commit leaves the reviewed
//! commit off the target's history, so the ancestry binding can never hold.
//! This judge runs only after the direct span and the merge landing have
//! both failed, and binds the review in one of two ways:
//!
//! - **Squashed landing.** A single-parent commit `S` on the completion's
//!   first-parent line names a request in its subject (`(#N)`), lies on the
//!   first-parent line of a target tip this run trusts, changes only paths
//!   the reviewed branch changed (or the task's record), and every path the
//!   reviewed branch changed has the same content at `S` as at the reviewed
//!   commit. The branch's change is read from where the reviewed commit
//!   left `S`'s first parent.
//! - **Review of the landed commit.** The reviewed commit itself is on the
//!   completion's first-parent line, on a trusted target line, and its
//!   subject names a request.
//!
//! In both, the content is compared at the landed commit, never at the tip:
//! a later change to the same files by other work does not undo a finished
//! task. After the landed commit, the first-parent line may hold only
//! merges, other request landings and commits that change planning records
//! only. The task's record may differ from the reviewed one only in its
//! status and Closeout. A reviewed commit the clone does not hold is refused
//! before this judge runs (`commit_of`); a history that cannot be read
//! refuses here.

use git2::{Oid, Repository};

use super::{
    blob_at, first_parent, is_ancestor_or_same, is_first_parent_ancestor, is_other_record,
    other_record_kept, reviewed_part, CompletionProof, Landing, StackingTips,
};
use crate::git::GitName;
use crate::workgraph::classify::is_planning_path;
use crate::workgraph::history;
use crate::workgraph::lifecycle::RecordView;
use crate::workgraph::record_match::pull_request;

/// The most first-parent commits walked back from the completion.
const WALK_LIMIT: usize = 50_000;

/// Bind `reviewed` through a squashed landing, or a review of the landed
/// commit itself. `None` when no such landing exists, so the caller keeps
/// its own refusal; `Some(Err)` names why a landing of this task does not
/// carry the review.
pub(super) fn squash_landing(
    repo: &Repository,
    task: &RecordView,
    landing: Landing<'_>,
    reviewed: Oid,
    receiving: &StackingTips,
) -> Option<Result<CompletionProof, String>> {
    let _judgment = history::judgment();
    let tips = receiving.landing_tips();
    if tips.is_empty() {
        return None;
    }
    if let Err(error) = history::check(repo) {
        return Some(Err(error.to_string()));
    }
    let start = landing.commit();
    let bound = match is_ancestor_or_same(repo, reviewed, start) {
        Ok(true) => reviewed_landed_commit(repo, task, landing, reviewed, &tips),
        Ok(false) => squashed(repo, task, landing, reviewed, &tips),
        Err(error) => Some(Err(error)),
    }?;
    // Only a landing this judge found speaks for the completion; with none,
    // the caller's own refusal (uncommitted code included) stands.
    if let (Ok(_), Landing::Worktree { changed, .. }) = (&bound, landing) {
        if let Some(path) = changed.iter().find(|path| !planning_or_record(path, task)) {
            return Some(Err(format!(
                "the completion also changes {}; a completion after a squashed landing changes planning records only",
                path.display()
            )));
        }
    }
    Some(bound)
}

/// The review was made on a commit that is itself on the completion's
/// first-parent line and names a request.
fn reviewed_landed_commit(
    repo: &Repository,
    task: &RecordView,
    landing: Landing<'_>,
    reviewed: Oid,
    tips: &[Oid],
) -> Option<Result<CompletionProof, String>> {
    let start = landing.commit();
    if !is_first_parent_ancestor(repo, reviewed, start) || !trusted(repo, reviewed, tips) {
        return None;
    }
    let names_request = match subject(repo, reviewed) {
        Ok(subject) => pull_request(&subject).is_some(),
        Err(error) => return Some(Err(error)),
    };
    if !names_request {
        return None;
    }
    Some(finish(repo, task, (landing, tips), reviewed, reviewed))
}

/// The reviewed commit is off the line; find the squashed commit that
/// carries exactly its change.
fn squashed(
    repo: &Repository,
    task: &RecordView,
    landing: Landing<'_>,
    reviewed: Oid,
    tips: &[Oid],
) -> Option<Result<CompletionProof, String>> {
    let start = landing.commit();
    let fork = match history::merge_base_opt(repo, reviewed, start) {
        Ok(Some(fork)) => fork,
        Ok(None) => return None,
        Err(error) => return Some(Err(error.to_string())),
    };
    let mut refusal = None;
    let mut cursor = Some(start);
    for _ in 0..WALK_LIMIT {
        let Some(at) = cursor else { break };
        match is_ancestor_or_same(repo, at, fork) {
            Ok(true) => break,
            Ok(false) => {}
            Err(error) => return Some(Err(error)),
        }
        let parent = match first_parent(repo, at) {
            Ok(parent) => parent,
            Err(error) => return Some(Err(error)),
        };
        let candidate = match is_candidate(repo, at, parent, tips) {
            Ok(candidate) => candidate,
            Err(error) => return Some(Err(error)),
        };
        if let (true, Some(parent)) = (candidate, parent) {
            match same_change(repo, task, reviewed, at, parent) {
                Ok(None) => return Some(finish(repo, task, (landing, tips), reviewed, at)),
                Ok(Some(problem)) => {
                    let named = match names_task(repo, at, &task.id) {
                        Ok(named) => named,
                        Err(error) => return Some(Err(error)),
                    };
                    if named && refusal.is_none() {
                        refusal = Some(format!(
                            "the squashed landing {at} of {} does not carry the reviewed commit {reviewed}: {problem}; review the result that landed",
                            task.id
                        ));
                    }
                }
                Err(error) => return Some(Err(error)),
            }
        }
        cursor = parent;
    }
    refusal.map(Err)
}

/// A single-parent commit on a trusted target line whose subject names a
/// request.
fn is_candidate(
    repo: &Repository,
    at: Oid,
    parent: Option<Oid>,
    tips: &[Oid],
) -> Result<bool, String> {
    if parent.is_none() {
        return Ok(false);
    }
    let commit = repo
        .find_commit(at)
        .map_err(|error| format!("cannot read commit {at}: {error}"))?;
    if history::parents(repo, &commit)
        .map_err(|error| error.to_string())?
        .len()
        != 1
    {
        return Ok(false);
    }
    Ok(pull_request(&subject(repo, at)?).is_some() && trusted(repo, at, tips))
}

/// Whether `squash` changes only what the reviewed branch changed, and
/// every path the branch changed has the reviewed content at `squash`.
/// `Some` names the first path that breaks it.
fn same_change(
    repo: &Repository,
    task: &RecordView,
    reviewed: Oid,
    squash: Oid,
    parent: Oid,
) -> Result<Option<String>, String> {
    let left = history::merge_base_opt(repo, reviewed, parent)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("the reviewed commit {reviewed} shares no history with {parent}"))?;
    let reviewed_paths = changed(repo, Some(left), reviewed)?;
    let own: Vec<&GitName> = reviewed_paths
        .iter()
        .filter(|path| path.bytes() != task.path.as_bytes())
        .collect();
    if own.is_empty() {
        return Ok(Some(
            "the reviewed commit changes nothing but the record".to_string(),
        ));
    }
    for path in changed(repo, Some(parent), squash)? {
        if path.bytes() != task.path.as_bytes() && !reviewed_paths.contains(&path) {
            return Ok(Some(format!(
                "it changes {}, which the reviewed branch did not change",
                path.display()
            )));
        }
    }
    let differing = changed(repo, Some(reviewed), squash)?;
    if let Some(path) = own.iter().find(|path| differing.contains(path)) {
        return Ok(Some(format!(
            "{} differs from the reviewed commit",
            path.display()
        )));
    }
    Ok(None)
}

/// The record and the commits after the landed commit decide the rest. A
/// record that leaves after the landing is judged against `tips`.
fn finish(
    repo: &Repository,
    task: &RecordView,
    (landing, tips): (Landing<'_>, &[Oid]),
    reviewed: Oid,
    landed: Oid,
) -> Result<CompletionProof, String> {
    let start = landing.commit();
    let mut cursor = start;
    while cursor != landed {
        let parent = first_parent(repo, cursor)?
            .ok_or_else(|| format!("the history from {start} to {landed} cannot be read"))?;
        let commit = repo
            .find_commit(cursor)
            .map_err(|error| format!("cannot read commit {cursor}: {error}"))?;
        let merge = history::parents(repo, &commit)
            .map_err(|error| error.to_string())?
            .len()
            > 1;
        let completing_commit = matches!(landing, Landing::Commit(at) if cursor == at);
        let target_landing = !completing_commit
            && trusted(repo, cursor, tips)
            && (merge || pull_request(&subject(repo, cursor)?).is_some());
        if !target_landing {
            let paths = changed(repo, Some(parent), cursor)?;
            if let Some(path) = paths.iter().find(|path| !planning_or_record(path, task)) {
                return Err(format!(
                    "{cursor} changes {} after the landing {landed} of the reviewed commit {reviewed}; only merges, other request landings and planning records may follow it",
                    path.display()
                ));
            }
            // Another task's or an epic's record is judged as on the direct
            // way: it may change its status and Closeout, and only a record
            // the branch added itself may leave.
            let tree = |oid: Oid| {
                repo.find_commit(oid)
                    .and_then(|commit| commit.tree())
                    .map_err(|error| format!("cannot read the tree of {oid}: {error}"))
            };
            let (before, after) = (tree(parent)?, tree(cursor)?);
            if let Some(path) = paths.iter().find(|path| {
                path.bytes() != task.path.as_bytes()
                    && is_other_record(path)
                    && !other_record_kept(repo, (&before, &after), path, reviewed, tips)
            }) {
                return Err(format!(
                    "{cursor} changes the record {} after the landing {landed} of the reviewed commit {reviewed}: a record the target holds may change only its status and Closeout after a review, and only a record the branch added itself may leave; review the result again",
                    path.display()
                ));
            }
        }
        cursor = parent;
    }
    let completed = match landing {
        Landing::Commit(at) => blob_at(repo, at, &task.path)?
            .ok_or_else(|| format!("{} is missing at completion {at}", task.path))?,
        Landing::Worktree { .. } => task.content.clone(),
    };
    let then = blob_at(repo, reviewed, &task.path)?.ok_or_else(|| {
        format!(
            "{} is not in the reviewed commit, so its scope was never reviewed",
            task.path
        )
    })?;
    if reviewed_part(&then) != reviewed_part(&completed) {
        return Err(format!(
            "the record changed outside its status and Closeout after the reviewed commit {reviewed}; review the result again"
        ));
    }
    Ok(CompletionProof {
        reviewed,
        landing_merge: Some(landed),
        span_head: reviewed,
        completion_tail: start,
    })
}

/// The paths that differ between `from` (or nothing) and `to`.
fn changed(repo: &Repository, from: Option<Oid>, to: Oid) -> Result<Vec<GitName>, String> {
    let tree = |oid: Oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| format!("cannot read the tree of {oid}: {error}"))
    };
    let after = tree(to)?;
    let before = from.map(tree).transpose()?;
    let diff = repo
        .diff_tree_to_tree(before.as_ref(), Some(&after), None)
        .map_err(|error| format!("cannot read the change to {to}: {error}"))?;
    Ok(crate::git::diff_paths(&diff))
}

fn subject(repo: &Repository, at: Oid) -> Result<String, String> {
    let commit = repo
        .find_commit(at)
        .map_err(|error| format!("cannot read commit {at}: {error}"))?;
    let message = commit.message_bytes();
    let line = message
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    // Request numbers are ASCII; any other byte cannot change the reading.
    Ok(line
        .iter()
        .map(|byte| {
            if byte.is_ascii() {
                char::from(*byte)
            } else {
                '?'
            }
        })
        .collect())
}

fn names_task(repo: &Repository, at: Oid, id: &str) -> Result<bool, String> {
    let commit = repo
        .find_commit(at)
        .map_err(|error| format!("cannot read commit {at}: {error}"))?;
    let message: String = commit
        .message_bytes()
        .iter()
        .map(|byte| {
            if byte.is_ascii() {
                char::from(*byte)
            } else {
                '?'
            }
        })
        .collect();
    let first = message.split('\n').next().unwrap_or_default();
    Ok(crate::workgraph::record_match::subject_ids(first)
        .iter()
        .chain(crate::workgraph::record_match::line_ids(&message).iter())
        .any(|named| named == id))
}

fn trusted(repo: &Repository, at: Oid, tips: &[Oid]) -> bool {
    tips.iter()
        .any(|tip| is_first_parent_ancestor(repo, at, *tip))
}

fn planning_or_record(path: &GitName, task: &RecordView) -> bool {
    path.bytes() == task.path.as_bytes()
        || path
            .rule_text()
            .is_ok_and(|text| !text.contains('\\') && is_planning_path(text))
}
