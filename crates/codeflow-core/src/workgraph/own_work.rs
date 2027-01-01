//! Shared judgment for whether a task's own commits changed a file outside
//! `project-management/`.
//!
//! Rule: only non-merge commits that belong to the task (its branch head or
//! reviewed commit and its own first-parent ancestors back to the boundary,
//! without what a merge commit's other parents bring) count; a merge commit
//! never counts as the task's own work.

use std::collections::BTreeSet;

use git2::{Oid, Repository};

use super::history;

/// Whether `path` sits inside `project-management/`.
#[must_use]
pub(crate) fn is_records_path(path: &[u8]) -> bool {
    path == b"project-management" || path.starts_with(b"project-management/")
}

/// Raw paths outside `project-management/` changed between `old` and `new`.
fn non_record_diff_paths(
    repo: &Repository,
    old: Option<&git2::Tree<'_>>,
    new: &git2::Tree<'_>,
) -> Result<BTreeSet<Vec<u8>>, git2::Error> {
    let diff = repo.diff_tree_to_tree(old, Some(new), None)?;
    let mut paths = BTreeSet::new();
    for delta in diff.deltas() {
        for raw in [delta.old_file().path_bytes(), delta.new_file().path_bytes()]
            .into_iter()
            .flatten()
        {
            if !is_records_path(raw) {
                paths.insert(raw.to_vec());
            }
        }
    }
    Ok(paths)
}

/// Raw paths outside `project-management/` changed by the single non-merge
/// commit `commit` against its first parent (or in its tree for a root
/// commit). A merge commit (`parents.len() > 1`) never counts as a task's own
/// work and yields an empty set.
pub(crate) fn commit_non_record_paths(
    repo: &Repository,
    commit: &git2::Commit<'_>,
) -> Result<BTreeSet<Vec<u8>>, git2::Error> {
    let parents = history::parents(repo, commit)?;
    if parents.len() > 1 {
        return Ok(BTreeSet::new());
    }
    let old_tree = match parents.first() {
        Some(&first) => Some(repo.find_commit(first)?.tree()?),
        None => None,
    };
    non_record_diff_paths(repo, old_tree.as_ref(), &commit.tree()?)
}

/// Whether the single non-merge commit `commit` changes at least one file
/// outside `project-management/`. A merge commit returns `Ok(false)`.
pub(crate) fn commit_changes_outside_records(
    repo: &Repository,
    commit: &git2::Commit<'_>,
) -> Result<bool, git2::Error> {
    Ok(!commit_non_record_paths(repo, commit)?.is_empty())
}

/// Collect all non-record paths changed by non-merge commits along `tip`'s
/// first-parent chain before `stop(oid, &commit)` returns `true`. Merge
/// commits on the chain are skipped so another parent's product files never
/// count for this branch.
pub(crate) fn branch_non_record_paths<F>(
    repo: &Repository,
    tip: Oid,
    mut stop: F,
) -> Result<BTreeSet<Vec<u8>>, git2::Error>
where
    F: FnMut(Oid, &git2::Commit<'_>) -> Result<bool, git2::Error>,
{
    let mut paths = BTreeSet::new();
    let mut current = tip;
    loop {
        let commit = repo.find_commit(current)?;
        if stop(current, &commit)? {
            break;
        }
        let parents = history::parents(repo, &commit)?;
        if parents.len() <= 1 {
            paths.extend(commit_non_record_paths(repo, &commit)?);
        }
        let Some(&first) = parents.first() else {
            break;
        };
        current = first;
    }
    Ok(paths)
}

/// Whether any non-merge commit along `tip`'s first-parent chain before
/// `stop(oid, &commit)` returns `true` changes a file outside
/// `project-management/`. Merge commits on the chain are skipped.
pub(crate) fn branch_changes_outside_records<F>(
    repo: &Repository,
    tip: Oid,
    mut stop: F,
) -> Result<bool, git2::Error>
where
    F: FnMut(Oid, &git2::Commit<'_>) -> Result<bool, git2::Error>,
{
    let mut current = tip;
    loop {
        let commit = repo.find_commit(current)?;
        if stop(current, &commit)? {
            return Ok(false);
        }
        let parents = history::parents(repo, &commit)?;
        if parents.len() <= 1 && commit_changes_outside_records(repo, &commit)? {
            return Ok(true);
        }
        let Some(&first) = parents.first() else {
            return Ok(false);
        };
        current = first;
    }
}

/// Whether `head`'s own non-merge commits (walking `head`'s first-parent
/// chain, skipping merges, stopping at any commit that equals or is an
/// ancestor of any commit in `stop_tips`) change a file outside
/// `project-management/`.
pub(crate) fn head_changes_outside_records(
    repo: &Repository,
    head: Oid,
    stop_tips: &[Oid],
) -> Result<bool, git2::Error> {
    branch_changes_outside_records(repo, head, |oid, _| {
        for &tip in stop_tips {
            if oid == tip || history::descendant_of(repo, tip, oid)? {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

/// Whether a single-task landing commit `commit` brings non-record work from
/// the task's own non-merge commits:
/// - For a non-merge commit (direct or squash): `commit` itself must change at
///   least one file outside `project-management/`.
/// - For a 2-parent merge commit `[first, second]`: the merged branch `second`
///   must have at least one non-merge commit along its first-parent chain back
///   to `first` (skipping merges) that changes a file outside
///   `project-management/`.
/// - For a merge of more than two parents (octopus / joined merge): returns
///   `Ok(false)`, since a multi-branch merge never counts as one task's own
///   work.
pub(crate) fn landing_changes_outside_records(
    repo: &Repository,
    commit: Oid,
) -> Result<bool, git2::Error> {
    let obj = repo.find_commit(commit)?;
    let parents = history::parents(repo, &obj)?;
    match parents.as_slice() {
        [] | [_] => commit_changes_outside_records(repo, &obj),
        [first, second] => head_changes_outside_records(repo, *second, &[*first]),
        _ => Ok(false),
    }
}
