//! Product work introduced by a line merge remains the receiving line's work.
use std::collections::BTreeSet;

use super::{
    finding, history, is_ancestor_or_same, owned_paths, Finding, Graph, Oid, Repository,
    BINDING_RULE,
};

/// The tip of a task branch's own target line, given only for the push of
/// that task branch (TSK-1149). A merge whose other parents are all already
/// on this tip is the branch's own sync of its line: its hand-resolved
/// hunks are the task's unreviewed work, which `codeflow ci` judges at
/// ready and at landing, not on a push for durability.
#[derive(Clone, Copy, Debug)]
pub(super) struct LineSyncTip(pub(super) Oid);

pub(super) fn findings(
    repo: &Repository,
    base: Oid,
    head: Oid,
    line: Option<&str>,
    graph: &Graph,
    reviewed: &[Oid],
    sync_tip: Option<LineSyncTip>,
) -> Result<Vec<Finding>, String> {
    let Some(line) = line.filter(|line| super::super::line_adoption::epic_id(line).is_ok()) else {
        return Ok(Vec::new());
    };
    let root = repo.workdir().unwrap_or_else(|| repo.path());
    let mut walk = history::revwalk(repo).map_err(|error| error.to_string())?;
    walk.push(head)
        .and_then(|()| walk.hide(base))
        .and_then(|()| walk.simplify_first_parent())
        .map_err(|error| error.to_string())?;
    let mut merges = Vec::new();
    for id in walk {
        let commit = repo
            .find_commit(id.map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        let parents = history::parents(repo, &commit).map_err(|error| error.to_string())?;
        if parents.len() > 1 {
            merges.push((commit.id(), parents));
        }
    }
    if merges.is_empty() {
        return Ok(Vec::new());
    }
    let default = super::default_target_name(repo)?;
    let target = super::imports::home_tip(repo, &default.name)?.ok_or_else(|| {
        format!(
            "published home `{}` is unavailable; fetch its full history",
            default.name
        )
    })?;
    let mut homes = BTreeSet::from([target]);
    let mut checked = BTreeSet::new();
    for task in graph.records.values() {
        let Some(home) = task.integration_target.as_deref() else {
            continue;
        };
        let home = super::super::work_start::logical_target(home);
        if home == line || !home.starts_with("integration/") || !checked.insert(home) {
            continue;
        }
        if let Some(tip) = super::imports::home_tip(repo, home)? {
            if super::super::work_start::check_epic_line(
                root,
                home,
                &default.name,
                &target.to_string(),
                &tip.to_string(),
            )
            .is_ok()
            {
                homes.insert(tip);
            }
        }
    }
    let project = super::super::amendment::project_at(repo, base)?;
    let mut found = Vec::new();
    // `merges` are newest-first along the first-parent chain, so each home's
    // `source_before` cursor advances monotonically instead of re-walking from
    // the home tip on every merge (TSK-1760).
    let mut home_cursors: std::collections::BTreeMap<Oid, Option<Oid>> =
        homes.iter().map(|&home| (home, Some(home))).collect();
    for (merge, parents) in merges {
        let first = parents[0];
        if let Some(LineSyncTip(tip)) = sync_tip {
            if line_sync(repo, &parents, tip)? {
                continue;
            }
        }
        // The range's base is already the receiving line's work: a task
        // branch that re-merges its target line brings nothing new from it.
        let mut hide: Vec<String> = reviewed
            .iter()
            .chain([&first, &base])
            .map(ToString::to_string)
            .collect();
        for (&home, cursor) in &mut home_cursors {
            if let Some(start) = *cursor {
                let next = source_before(repo, start, merge)?;
                *cursor = next;
                if let Some(source) = next {
                    hide.push(source.to_string());
                }
            }
            let _ = home;
        }
        let refs: Vec<_> = hide.iter().map(String::as_str).collect();
        for path in owned_paths(root, &merge.to_string(), &refs)? {
            if super::super::classify::path_sets().adopter_facing_any_case(&path, &project) {
                found.push(finding(BINDING_RULE, format!("receiving line `{line}` introduces {path} through merge {merge}, an adopter-facing path brought onto the line outside its verified source and every reviewed task head; land it on the line only from a task head whose completion records an approving review at that head, or, where a task's pull request into the line carries the merge, carry the work through that receiving task's pull request and review the result before landing")));
            }
        }
    }
    Ok(found)
}

/// Whether a merge only brings in its own target line: every parent other
/// than the first is the line's tip or an ancestor of it. The facts are the
/// merge's parents and the line's tip, so a merge of anything the line does
/// not hold, `main` included, is judged as before.
fn line_sync(repo: &Repository, parents: &[Oid], tip: Oid) -> Result<bool, String> {
    for parent in &parents[1..] {
        if !is_ancestor_or_same(repo, *parent, tip)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A home imported later from this receiver cannot authorize the receiver's
/// merge. Use only the earlier source version on that home's first-parent line.
fn source_before(repo: &Repository, mut source: Oid, merge: Oid) -> Result<Option<Oid>, String> {
    // Unrelated histories cannot share any commit on `source`'s chain.
    if history::merge_base_opt(repo, source, merge)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Ok(None);
    }
    loop {
        if source != merge && is_ancestor_or_same(repo, source, merge)? {
            return Ok(Some(source));
        }
        let Some(parent) = super::first_parent(repo, source)? else {
            return Ok(None);
        };
        source = parent;
    }
}
