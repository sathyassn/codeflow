//! A record's status judged one step per commit (TSK-1036, issues #400 and
//! #424).
//!
//! A range is judged on each commit's own change, never only on its
//! endpoints: every commit is compared with each of its parents. A
//! parent-to-commit change is accepted when it is one legal transition, or,
//! for a merge that took another parent's status, when that parent's
//! first-parent chain from the point it meets this parent's history is a
//! chain of legal steps and this parent still holds the status of that
//! meeting point. So a sync that brings `blocked -> todo -> complete` from
//! the target passes; the same history merged in one step or two gets the
//! same verdict; and a terminal status entered and left inside one range
//! (`todo -> cancelled -> todo`) is refused although its endpoints match.
//!
//! The record is followed by its id, at every path a record of its kind
//! may live at, so moving it between record paths is no gap. A record that
//! disappears (deleted, or parked off the record paths) and comes back is
//! judged from the status it last held before the gap, never as a new
//! record: `todo -> cancelled`, a deletion, then `todo` is refused like the
//! direct edit. Only a record no earlier commit of the range, nor the
//! boundary it starts from, holds is a creation.
//!
//! The judgment covers the history supplied and verified. History that
//! cannot be read (a shallow boundary, a missing object, an unparsable
//! record, an overlay) refuses with its cause; it never falls back to the
//! endpoints. No ref is consulted, so no remote-tracking ref or
//! default-branch tip exempts a step. A rebase or squash that erased a step
//! cannot be recovered and is not claimed. This proves transition legality
//! only, never review or authorship.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use git2::{Oid, Repository};

use super::history;
use super::lifecycle::RecordView;
use super::work_start::RecordKind;

/// The start of every refusal for status history that cannot be read.
pub const UNREADABLE: &str = "status history cannot be read";

/// Why the status history could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The clone is shallow inside the history the judgment reads.
    Shallow,
    /// A commit, tree or blob is missing from the object store.
    MissingObject,
    /// A version of the record does not parse.
    Unparsable,
    /// A graft or replace ref overlays the recorded history.
    Overlay,
}

impl Cause {
    /// The label printed in the refusal, which [`remedy_for`] reads back.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Shallow => "shallow history",
            Self::MissingObject => "missing object",
            Self::Unparsable => "unparsable record",
            Self::Overlay => "history overlay",
        }
    }

    fn all() -> [Self; 4] {
        [
            Self::Shallow,
            Self::MissingObject,
            Self::Unparsable,
            Self::Overlay,
        ]
    }
}

/// The step that clears an unreadable-history refusal, by its cause, or
/// `None` for a message this module did not write. Each names its cause, so
/// a fetch is never offered for a record that only an edit repairs.
#[must_use]
pub fn remedy_for(message: &str) -> Option<&'static str> {
    let cause = Cause::all()
        .into_iter()
        .find(|cause| message.contains(&format!("{UNREADABLE} ({}):", cause.label())))?;
    Some(match cause {
        Cause::Shallow => "the clone is shallow: fetch the full history (`git fetch --unshallow`, or a checkout with full depth), then judge the range again",
        Cause::MissingObject => "an object is missing: fetch it (`git fetch`) or repair the object store (`git fsck` names what is lost), then judge the range again",
        Cause::Unparsable => "a version of the record does not parse: fix that record in the commit the message names (rewrite the branch with `git rebase -i` before review); a fetch does not repair it",
        Cause::Overlay => "a graft or replace ref overlays the history: remove it (`git replace -d <object>`), or judge from a clean clone",
    })
}

/// History that cannot be read, with its cause.
#[derive(Debug, Clone)]
pub struct Unreadable {
    pub cause: Cause,
    pub detail: String,
}

impl Unreadable {
    fn new(cause: Cause, detail: impl std::fmt::Display) -> Self {
        Self {
            cause,
            detail: detail.to_string(),
        }
    }

    fn git(error: &git2::Error) -> Self {
        let text = error.message().to_string();
        if text.contains("shallow") {
            Self::new(Cause::Shallow, text)
        } else if text.contains("cannot verify history") {
            Self::new(Cause::Overlay, text)
        } else {
            Self::new(Cause::MissingObject, text)
        }
    }

    /// The refusal text.
    #[must_use]
    pub fn message(&self) -> String {
        format!("{UNREADABLE} ({}): {}", self.cause.label(), self.detail)
    }
}

/// The steps of one record over a range.
#[derive(Debug, Default)]
pub struct Steps {
    /// One refusal per illegal step, or the one unreadable-history refusal.
    pub problems: Vec<String>,
    /// Every step was read and legal, and the record was present at every
    /// commit and parent read: the range's status change is proven step by
    /// step, so a refusal of its endpoints alone may be lifted.
    pub proven: bool,
}

/// Judge the record `id` of `kind` over `base..head`, followed by the id
/// its frontmatter states, at every record path of its kind.
#[must_use]
pub fn judge(repo: &Repository, base: Oid, head: Oid, kind: RecordKind, id: &str) -> Steps {
    let _judgment = history::judgment();
    match StatusIndex::new(repo, base, head) {
        Ok(mut index) => index.judge_record(kind, id),
        Err(unreadable) => Steps {
            problems: vec![unreadable.message()],
            proven: false,
        },
    }
}

/// The statuses a change made on top of `tip` starts from (the working
/// tree's step): the status of record `id` at `tip`, or, where `tip` holds
/// none, the status each nearest earlier holder in `base..tip` (or the
/// boundary) had; `None` alone for a record never held there.
///
/// # Errors
/// Returns the unreadable-history refusal.
pub fn starts_at(
    repo: &Repository,
    base: Oid,
    tip: Oid,
    kind: RecordKind,
    id: &str,
) -> Result<Vec<Option<String>>, String> {
    let _judgment = history::judgment();
    let mut index = StatusIndex::new(repo, base, tip).map_err(|unreadable| unreadable.message())?;
    let (_, starts) = index.judge_record_with_starts(kind, id, tip);
    starts
}

/// The status `kind` records start from when created.
fn created(kind: RecordKind) -> &'static str {
    match kind {
        RecordKind::Task => "todo",
        RecordKind::Epic | RecordKind::Spec => "draft",
    }
}

/// Whether `from -> to` is one legal step for `kind`.
///
/// # Errors
/// Returns the reason the transition is refused.
pub fn step_allowed(kind: RecordKind, from: Option<&str>, to: &str) -> Result<(), &'static str> {
    let from = from.unwrap_or(created(kind));
    if from == to {
        return Ok(());
    }
    match kind {
        RecordKind::Task => super::lifecycle::task_transition_allowed(from, to),
        RecordKind::Epic => super::lifecycle::epic_transition_allowed(from, to),
        RecordKind::Spec => super::lifecycle::spec_transition_allowed(from, to),
    }
}

/// What a record file states: its id and status, or why it does not parse.
type Parsed = Result<(String, String), String>;

/// One tree entry: its name, object id and kind.
type Entry = (String, Oid, Option<git2::ObjectType>);

/// Full inventory of `base`'s `project-management/` tree for one `RecordKind`.
struct BaseSnapshot {
    pm_tree: Option<Oid>,
    epics_tree: Option<Oid>,
    by_id: HashMap<String, Vec<(Oid, String)>>,
    unparsable_by_stem: HashMap<String, Vec<(String, String)>>,
}

/// Whether `base` could be indexed cleanly for a `RecordKind`, or whether
/// commits must fall back to direct cached directory scanning.
enum BaseKindState {
    Clean(BaseSnapshot),
    Fallback,
}

/// Incremental diff overlay from `base`'s `project-management/` tree to
/// another commit's `project-management/` tree for one `RecordKind`.
#[derive(Default)]
struct TreeOverlay {
    /// Non-UTF-8 record-directory entry `(dir, display)` found in this tree.
    non_utf8: Option<(String, String)>,
    /// Record paths from `base` that were modified or deleted in this tree.
    replaced_paths: HashSet<String>,
    /// Valid `(blob, path)` entries added or modified in this tree, by id.
    added_to_id: HashMap<String, Vec<(Oid, String)>>,
    /// Unparsable `(path, error)` entries added or modified, by filename stem.
    added_unparsable_by_stem: HashMap<String, Vec<(String, String)>>,
}

/// Shared, incremental record-status index for judging one or many records
/// over `base..head` (TSK-1760).
///
/// Walks `base..head` once, scans `base`'s record tree once per `RecordKind`,
/// indexes every distinct `project-management/` tree as a diff overlay from
/// `base`, and caches parsed `(id, status)` pairs by `(RecordKind, blob_oid)`.
pub(crate) struct StatusIndex<'r> {
    repo: &'r Repository,
    base: Oid,
    commits: Vec<Oid>,
    in_range: HashSet<Oid>,
    parent_lists: HashMap<Oid, Vec<Oid>>,
    pm_trees: HashMap<Oid, Option<Oid>>,
    descendants: HashMap<(Oid, Oid), bool>,
    parsed: HashMap<(RecordKind, Oid), Parsed>,
    base_snapshots: HashMap<RecordKind, BaseKindState>,
    overlays: HashMap<(RecordKind, Option<Oid>), Result<Rc<TreeOverlay>, Unreadable>>,
    #[cfg(test)]
    blob_parses: usize,
    /// Record directories read from git to classify overlay entries.
    #[cfg(test)]
    dir_reads: usize,
}

impl<'r> StatusIndex<'r> {
    /// Build a shared index for `base..head`, reading the range walk once.
    ///
    /// # Errors
    /// Returns [`Unreadable`] when history verification or the range walk fails.
    pub(crate) fn new(repo: &'r Repository, base: Oid, head: Oid) -> Result<Self, Unreadable> {
        let mut walk = history::revwalk(repo).map_err(|error| Unreadable::git(&error))?;
        walk.push(head)
            .and_then(|()| walk.hide(base))
            .map_err(|error| Unreadable::git(&error))?;
        let commits = walk
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| Unreadable::git(&error))?;
        let in_range = commits.iter().copied().collect();
        Ok(Self {
            repo,
            base,
            commits,
            in_range,
            parent_lists: HashMap::new(),
            pm_trees: HashMap::new(),
            descendants: HashMap::new(),
            parsed: HashMap::new(),
            base_snapshots: HashMap::new(),
            overlays: HashMap::new(),
            #[cfg(test)]
            blob_parses: 0,
            #[cfg(test)]
            dir_reads: 0,
        })
    }

    /// Judge one record `id` of `kind` over the indexed range.
    pub(crate) fn judge_record(&mut self, kind: RecordKind, id: &str) -> Steps {
        let mut walker = RecordWalker::new(self, kind, id);
        match walker.range() {
            Ok(problems) => Steps {
                proven: problems.is_empty() && !walker.absent,
                problems,
            },
            Err(unreadable) => Steps {
                problems: vec![unreadable.message()],
                proven: false,
            },
        }
    }

    /// Judge one record `id` of `kind` over the indexed range and compute its
    /// starting statuses at `tip` (for working-tree validation) in one pass.
    pub(crate) fn judge_record_with_starts(
        &mut self,
        kind: RecordKind,
        id: &str,
        tip: Oid,
    ) -> (Steps, Result<Vec<Option<String>>, String>) {
        let mut walker = RecordWalker::new(self, kind, id);
        let steps = match walker.range() {
            Ok(problems) => Steps {
                proven: problems.is_empty() && !walker.absent,
                problems,
            },
            Err(unreadable) => {
                let message = unreadable.message();
                return (
                    Steps {
                        problems: vec![message.clone()],
                        proven: false,
                    },
                    Err(message),
                );
            }
        };
        let starts = walker
            .starts(tip)
            .map_err(|unreadable| unreadable.message());
        (steps, starts)
    }

    fn guarded_parents(&mut self, commit: Oid) -> Result<Vec<Oid>, Unreadable> {
        if let Some(found) = self.parent_lists.get(&commit) {
            return Ok(found.clone());
        }
        let found = self
            .repo
            .find_commit(commit)
            .map_err(|error| Unreadable::new(Cause::MissingObject, error.message()))?;
        let list = history::parents(self.repo, &found).map_err(|error| Unreadable::git(&error))?;
        self.parent_lists.insert(commit, list.clone());
        Ok(list)
    }

    fn descendant_of(&mut self, descendant: Oid, ancestor: Oid) -> Result<bool, Unreadable> {
        if descendant == ancestor {
            return Ok(true);
        }
        if let Some(&known) = self.descendants.get(&(descendant, ancestor)) {
            return Ok(known);
        }
        let result = history::descendant_of(self.repo, descendant, ancestor)
            .map_err(|error| Unreadable::git(&error))?;
        self.descendants.insert((descendant, ancestor), result);
        Ok(result)
    }

    fn pm_tree_of(&mut self, commit: Oid) -> Result<Option<Oid>, Unreadable> {
        if let Some(&cached) = self.pm_trees.get(&commit) {
            return Ok(cached);
        }
        let missing = |error: git2::Error| Unreadable::new(Cause::MissingObject, error.message());
        let tree = self
            .repo
            .find_commit(commit)
            .and_then(|found| found.tree())
            .map_err(missing)?;
        let pm = tree
            .get_name("project-management")
            .filter(|entry| entry.kind() == Some(git2::ObjectType::Tree))
            .map(|entry| entry.id());
        self.pm_trees.insert(commit, pm);
        Ok(pm)
    }

    fn parse_blob(&mut self, kind: RecordKind, blob: Oid) -> Result<Parsed, Unreadable> {
        if let Some(parsed) = self.parsed.get(&(kind, blob)) {
            return Ok(parsed.clone());
        }
        #[cfg(test)]
        {
            self.blob_parses += 1;
        }
        let found = self
            .repo
            .find_blob(blob)
            .map_err(|error| Unreadable::new(Cause::MissingObject, error.message()))?;
        let parsed = std::str::from_utf8(found.content())
            .map_err(|error| error.to_string())
            .and_then(|text| RecordView::parse_id_and_status(kind, text));
        self.parsed.insert((kind, blob), parsed.clone());
        Ok(parsed)
    }

    fn subtree(
        &self,
        tree: &git2::Tree<'_>,
        path: &str,
    ) -> Result<Option<git2::Tree<'r>>, Unreadable> {
        let missing = |error: git2::Error| Unreadable::new(Cause::MissingObject, error.message());
        let entry = match tree.get_path(std::path::Path::new(path)) {
            Ok(entry) => entry,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(missing(error)),
        };
        if entry.kind() != Some(git2::ObjectType::Tree) {
            return Ok(None);
        }
        self.repo.find_tree(entry.id()).map(Some).map_err(missing)
    }

    /// Direct directory scan of `commit` for `kind` (used once for `base` and
    /// as the fallback when `base` itself has unreadable record dirs/blobs).
    fn record_files(
        &self,
        commit: Oid,
        kind: RecordKind,
    ) -> Result<Vec<(Oid, String)>, Unreadable> {
        let missing = |error: git2::Error| Unreadable::new(Cause::MissingObject, error.message());
        let tree = self
            .repo
            .find_commit(commit)
            .and_then(|found| found.tree())
            .map_err(missing)?;
        let epics_dir = "project-management/epics";
        let mut dirs = vec![
            "project-management/tasks".to_string(),
            "project-management/specs".to_string(),
            epics_dir.to_string(),
        ];
        if let Some(epics) = self.subtree(&tree, epics_dir)? {
            for (name, _, entry_kind) in entries(&epics, epics_dir, commit)? {
                if entry_kind == Some(git2::ObjectType::Tree) {
                    dirs.push(format!("{epics_dir}/{name}"));
                    dirs.push(format!("{epics_dir}/{name}/tasks"));
                }
            }
        }
        let mut files = Vec::new();
        for dir in dirs {
            let Some(sub) = self.subtree(&tree, &dir)? else {
                continue;
            };
            for (name, blob, entry_kind) in entries(&sub, &dir, commit)? {
                let path = format!("{dir}/{name}");
                if entry_kind == Some(git2::ObjectType::Blob)
                    && super::work_start::record_kind_for_tree_path(&path) == Some(kind)
                {
                    files.push((blob, path));
                }
            }
        }
        Ok(files)
    }

    fn ensure_base_snapshot(&mut self, kind: RecordKind) {
        if self.base_snapshots.contains_key(&kind) {
            return;
        }
        let state = match self.build_base_snapshot(kind) {
            Ok(snapshot) => BaseKindState::Clean(snapshot),
            Err(_) => BaseKindState::Fallback,
        };
        self.base_snapshots.insert(kind, state);
    }

    fn build_base_snapshot(&mut self, kind: RecordKind) -> Result<BaseSnapshot, Unreadable> {
        let pm_tree = self.pm_tree_of(self.base)?;
        let epics_tree = match pm_tree {
            Some(oid) => {
                let missing =
                    |error: git2::Error| Unreadable::new(Cause::MissingObject, error.message());
                let tree = self.repo.find_tree(oid).map_err(missing)?;
                tree.get_name("epics")
                    .filter(|entry| entry.kind() == Some(git2::ObjectType::Tree))
                    .map(|entry| entry.id())
            }
            None => None,
        };
        let mut by_id: HashMap<String, Vec<(Oid, String)>> = HashMap::new();
        let mut unparsable_by_stem: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (blob, path) in self.record_files(self.base, kind)? {
            match self.parse_blob(kind, blob)? {
                Ok((id, _)) => by_id.entry(id).or_default().push((blob, path)),
                Err(error) => {
                    if let Some(stem) = path.rsplit('/').next().and_then(markdown_stem) {
                        unparsable_by_stem
                            .entry(stem.to_string())
                            .or_default()
                            .push((path, error));
                    }
                }
            }
        }
        Ok(BaseSnapshot {
            pm_tree,
            epics_tree,
            by_id,
            unparsable_by_stem,
        })
    }

    fn overlay_for(
        &mut self,
        kind: RecordKind,
        pm_tree: Option<Oid>,
        base_pm_tree: Option<Oid>,
        base_epics_tree: Option<Oid>,
    ) -> Result<Rc<TreeOverlay>, Unreadable> {
        if let Some(cached) = self.overlays.get(&(kind, pm_tree)) {
            return cached.clone();
        }
        let built = self.build_overlay(kind, pm_tree, base_pm_tree, base_epics_tree);
        self.overlays.insert((kind, pm_tree), built.clone());
        built
    }

    fn build_overlay(
        &mut self,
        kind: RecordKind,
        pm_tree: Option<Oid>,
        base_pm_tree: Option<Oid>,
        base_epics_tree: Option<Oid>,
    ) -> Result<Rc<TreeOverlay>, Unreadable> {
        if pm_tree == base_pm_tree {
            return Ok(Rc::new(TreeOverlay::default()));
        }
        let Some(commit_pm_oid) = pm_tree else {
            return Ok(Rc::new(TreeOverlay::default()));
        };
        let missing = |error: git2::Error| Unreadable::new(Cause::MissingObject, error.message());
        let commit_pm = self.repo.find_tree(commit_pm_oid).map_err(missing)?;
        let base_pm = base_pm_tree
            .map(|oid| self.repo.find_tree(oid))
            .transpose()
            .map_err(missing)?;

        let mut overlay = TreeOverlay::default();
        // Check `epics/` direct entries when that subtree changed so even an
        // empty non-UTF-8 directory under `project-management/epics` is caught.
        let commit_epics = commit_pm
            .get_name("epics")
            .filter(|entry| entry.kind() == Some(git2::ObjectType::Tree))
            .map(|entry| entry.id());
        if commit_epics != base_epics_tree {
            if let Some(epics_oid) = commit_epics {
                let epics_tree = self.repo.find_tree(epics_oid).map_err(missing)?;
                for entry in &epics_tree {
                    let name = crate::git::GitName::from_bytes(entry.name_bytes());
                    if name.rule_text().is_err() {
                        overlay.non_utf8 = Some((
                            "project-management/epics".to_string(),
                            name.display().to_string(),
                        ));
                        return Ok(Rc::new(overlay));
                    }
                }
            }
        }

        let diff = self
            .repo
            .diff_tree_to_tree(base_pm.as_ref(), Some(&commit_pm), None)
            .map_err(missing)?;
        // Each record directory is read once per overlay: libgit2 caches no
        // tree over 4 KiB, so a path lookup per changed record would read
        // and parse the whole directory again for every record.
        let mut dirs: HashMap<String, Option<git2::Tree<'r>>> = HashMap::new();
        for delta in diff.deltas() {
            if delta.status() != git2::Delta::Added {
                if let Some(old_bytes) = delta.old_file().path_bytes() {
                    if let Ok(rel) = crate::git::GitName::from_bytes(old_bytes).rule_text() {
                        let full = format!("project-management/{rel}");
                        if super::work_start::record_kind_for_tree_path(&full) == Some(kind) {
                            overlay.replaced_paths.insert(full);
                        }
                    }
                }
            }
            if delta.status() != git2::Delta::Deleted {
                let new_file = delta.new_file();
                if let Some(new_bytes) = new_file.path_bytes() {
                    if let Some(bad) = invalid_record_dir_component(new_bytes) {
                        overlay.non_utf8 = Some(bad);
                        return Ok(Rc::new(overlay));
                    }
                    if let Ok(rel) = crate::git::GitName::from_bytes(new_bytes).rule_text() {
                        let full = format!("project-management/{rel}");
                        if super::work_start::record_kind_for_tree_path(&full) == Some(kind) {
                            let is_blob = match self.entry_kind_in(&commit_pm, rel, &mut dirs) {
                                Ok(found) => found == Some(git2::ObjectType::Blob),
                                Err(error) => return Err(missing(error)),
                            };
                            if is_blob {
                                let blob = new_file.id();
                                match self.parse_blob(kind, blob)? {
                                    Ok((id, _)) => {
                                        overlay
                                            .added_to_id
                                            .entry(id)
                                            .or_default()
                                            .push((blob, full));
                                    }
                                    Err(error) => {
                                        if let Some(stem) =
                                            full.rsplit('/').next().and_then(markdown_stem)
                                        {
                                            overlay
                                                .added_unparsable_by_stem
                                                .entry(stem.to_string())
                                                .or_default()
                                                .push((full, error));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(Rc::new(overlay))
    }

    /// The kind of the entry at `rel` under `root` as `Tree::get_path` finds
    /// it, or `None` when there is none, reading each parent directory once
    /// per `dirs`.
    fn entry_kind_in(
        &mut self,
        root: &git2::Tree<'r>,
        rel: &str,
        dirs: &mut HashMap<String, Option<git2::Tree<'r>>>,
    ) -> Result<Option<git2::ObjectType>, git2::Error> {
        let Some((dir, name)) = rel.rsplit_once('/') else {
            return Ok(root.get_name(rel).and_then(|entry| entry.kind()));
        };
        if !dirs.contains_key(dir) {
            #[cfg(test)]
            {
                self.dir_reads += 1;
            }
            let tree = match root.get_path(std::path::Path::new(dir)) {
                Ok(entry) if entry.kind() == Some(git2::ObjectType::Tree) => {
                    Some(self.repo.find_tree(entry.id())?)
                }
                Ok(_) => None,
                Err(error) if error.code() == git2::ErrorCode::NotFound => None,
                Err(error) => return Err(error),
            };
            dirs.insert(dir.to_string(), tree);
        }
        Ok(dirs
            .get(dir)
            .and_then(Option::as_ref)
            .and_then(|tree| tree.get_name(name))
            .and_then(|entry| entry.kind()))
    }

    fn locate_direct(
        &mut self,
        commit: Oid,
        kind: RecordKind,
        target_id: &str,
    ) -> Result<Option<(Oid, String)>, Unreadable> {
        let mut holders = Vec::new();
        for (blob, path) in self.record_files(commit, kind)? {
            match self.parse_blob(kind, blob)? {
                Ok((id, _)) if id == target_id => holders.push((blob, path)),
                Ok(_) => {}
                Err(error) => {
                    let named = path
                        .rsplit('/')
                        .next()
                        .and_then(markdown_stem)
                        .is_some_and(|stem| stem == target_id);
                    if named {
                        return Err(Unreadable::new(
                            Cause::Unparsable,
                            format!("{path} at {}: {error}", short(commit)),
                        ));
                    }
                }
            }
        }
        if holders.len() > 1 {
            let paths = holders
                .iter()
                .map(|(_, path)| path.as_str())
                .collect::<Vec<_>>();
            return Err(Unreadable::new(
                Cause::Unparsable,
                format!(
                    "{target_id} is held by more than one record file at {}: {}",
                    short(commit),
                    paths.join(", ")
                ),
            ));
        }
        Ok(holders.pop())
    }

    /// Locate `(blob, path)` holding `(kind, target_id)` at `commit`, using the
    /// shared `base` snapshot + per-`pm_tree` overlay in O(1) amortized time.
    fn locate(
        &mut self,
        commit: Oid,
        kind: RecordKind,
        target_id: &str,
    ) -> Result<Option<(Oid, String)>, Unreadable> {
        self.ensure_base_snapshot(kind);
        let (base_pm_tree, base_epics_tree) = match self.base_snapshots.get(&kind) {
            Some(BaseKindState::Clean(snap)) => (snap.pm_tree, snap.epics_tree),
            _ => return self.locate_direct(commit, kind, target_id),
        };
        let pm_tree = self.pm_tree_of(commit)?;
        if pm_tree.is_none() {
            return Ok(None);
        }
        let overlay = self.overlay_for(kind, pm_tree, base_pm_tree, base_epics_tree)?;
        if let Some((dir, display)) = &overlay.non_utf8 {
            return Err(Unreadable::new(
                Cause::Unparsable,
                format!(
                    "a name under {dir} at {} is not UTF-8: {display}",
                    short(commit)
                ),
            ));
        }
        let Some(BaseKindState::Clean(base_snap)) = self.base_snapshots.get(&kind) else {
            return self.locate_direct(commit, kind, target_id);
        };
        if let Some(entries) = base_snap.unparsable_by_stem.get(target_id) {
            for (path, error) in entries {
                if !overlay.replaced_paths.contains(path) {
                    return Err(Unreadable::new(
                        Cause::Unparsable,
                        format!("{path} at {}: {error}", short(commit)),
                    ));
                }
            }
        }
        if let Some(entries) = overlay.added_unparsable_by_stem.get(target_id) {
            if let Some((path, error)) = entries.first() {
                return Err(Unreadable::new(
                    Cause::Unparsable,
                    format!("{path} at {}: {error}", short(commit)),
                ));
            }
        }
        let mut holders: Vec<(Oid, String)> = Vec::new();
        if let Some(base_holders) = base_snap.by_id.get(target_id) {
            for (blob, path) in base_holders {
                if !overlay.replaced_paths.contains(path) {
                    holders.push((*blob, path.clone()));
                }
            }
        }
        if let Some(added) = overlay.added_to_id.get(target_id) {
            holders.extend(added.iter().cloned());
        }
        if holders.len() > 1 {
            let paths = holders
                .iter()
                .map(|(_, path)| path.as_str())
                .collect::<Vec<_>>();
            return Err(Unreadable::new(
                Cause::Unparsable,
                format!(
                    "{target_id} is held by more than one record file at {}: {}",
                    short(commit),
                    paths.join(", ")
                ),
            ));
        }
        Ok(holders.pop())
    }
}

/// Check whether a path relative to `project-management/` contains a non-UTF-8
/// component in any directory that [`StatusIndex::record_files`] inspects:
/// `tasks/<X>`, `specs/<X>`, `epics/<X>`, `epics/<E>/<X>`, `epics/<E>/tasks/<X>`.
fn invalid_record_dir_component(rel_bytes: &[u8]) -> Option<(String, String)> {
    let parts: Vec<&[u8]> = rel_bytes.split(|byte| *byte == b'/').collect();
    let check = |dir: String, comp: &[u8]| -> Option<(String, String)> {
        let name = crate::git::GitName::from_bytes(comp);
        name.rule_text()
            .is_err()
            .then(|| (dir, name.display().to_string()))
    };
    match parts.as_slice() {
        [b"tasks", child, ..] => check("project-management/tasks".to_string(), child),
        [b"specs", child, ..] => check("project-management/specs".to_string(), child),
        [b"epics", epic] => check("project-management/epics".to_string(), epic),
        [b"epics", epic, b"tasks", child, ..] => {
            if let Some(bad) = check("project-management/epics".to_string(), epic) {
                return Some(bad);
            }
            let epic_git = crate::git::GitName::from_bytes(epic);
            let epic_name = epic_git.rule_text().ok()?;
            check(format!("project-management/epics/{epic_name}/tasks"), child)
        }
        [b"epics", epic, child] | [b"epics", epic, child, ..] => {
            if let Some(bad) = check("project-management/epics".to_string(), epic) {
                return Some(bad);
            }
            let epic_git = crate::git::GitName::from_bytes(epic);
            let epic_name = epic_git.rule_text().ok()?;
            check(format!("project-management/epics/{epic_name}"), child)
        }
        _ => None,
    }
}

struct RecordWalker<'a, 'r> {
    index: &'a mut StatusIndex<'r>,
    kind: RecordKind,
    id: &'a str,
    found: HashMap<Oid, Option<(Oid, String)>>,
    steps: HashMap<(Oid, usize), bool>,
    /// Steps being judged, so a chain that reaches itself is refused.
    open: HashSet<(Oid, usize)>,
    absent: bool,
}

fn short(oid: Oid) -> String {
    oid.to_string()[..12].to_string()
}

/// The stem of a `.md` file name (any case of `md`), else `None`.
fn markdown_stem(name: &str) -> Option<&str> {
    let (stem, extension) = name.rsplit_once('.')?;
    extension.eq_ignore_ascii_case("md").then_some(stem)
}

/// The entries of `tree` (under `dir`). A name that is not UTF-8 cannot be
/// told from a record path, so it refuses, as the record inventory does.
fn entries(tree: &git2::Tree<'_>, dir: &str, commit: Oid) -> Result<Vec<Entry>, Unreadable> {
    let mut entries = Vec::new();
    for entry in tree {
        let name = crate::git::GitName::from_bytes(entry.name_bytes());
        let Ok(text) = name.rule_text() else {
            return Err(Unreadable::new(
                Cause::Unparsable,
                format!(
                    "a name under {dir} at {} is not UTF-8: {}",
                    short(commit),
                    name.display()
                ),
            ));
        };
        entries.push((text.to_string(), entry.id(), entry.kind()));
    }
    Ok(entries)
}

impl<'a, 'r> RecordWalker<'a, 'r> {
    fn new(index: &'a mut StatusIndex<'r>, kind: RecordKind, id: &'a str) -> Self {
        Self {
            index,
            kind,
            id,
            found: HashMap::new(),
            steps: HashMap::new(),
            open: HashSet::new(),
            absent: false,
        }
    }

    fn locate(&mut self, commit: Oid) -> Result<Option<(Oid, String)>, Unreadable> {
        if let Some(found) = self.found.get(&commit) {
            return Ok(found.clone());
        }
        let found = self.index.locate(commit, self.kind, self.id)?;
        self.found.insert(commit, found.clone());
        Ok(found)
    }

    fn guarded_parents(&mut self, commit: Oid) -> Result<Vec<Oid>, Unreadable> {
        self.index.guarded_parents(commit)
    }

    /// The record's blob at `commit`, `None` when no record holds the id.
    fn blob(&mut self, commit: Oid) -> Result<Option<Oid>, Unreadable> {
        Ok(self.locate(commit)?.map(|(blob, _)| blob))
    }

    /// The record's status at `commit`, `None` when absent there.
    fn status(&mut self, commit: Oid) -> Result<Option<String>, Unreadable> {
        let Some((blob, path)) = self.locate(commit)? else {
            self.absent = true;
            return Ok(None);
        };
        match self.index.parse_blob(self.kind, blob)? {
            Ok((_, status)) => Ok(Some(status)),
            Err(error) => Err(Unreadable::new(
                Cause::Unparsable,
                format!("{path} at {}: {error}", short(commit)),
            )),
        }
    }

    /// The statuses a change from `parent` starts from: the record's status
    /// at `parent`; where `parent` holds no record, the status each nearest
    /// earlier holder had, through the commits of the range and at the
    /// boundary it starts from; `None` only when no earlier commit holds
    /// one, a creation.
    fn starts(&mut self, parent: Oid) -> Result<Vec<Option<String>>, Unreadable> {
        if let Some(status) = self.status(parent)? {
            return Ok(vec![Some(status)]);
        }
        let mut held = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![parent];
        while let Some(commit) = stack.pop() {
            if !seen.insert(commit) {
                continue;
            }
            if let Some(status) = self.status(commit)? {
                if !held.contains(&status) {
                    held.push(status);
                }
                continue;
            }
            if self.index.in_range.contains(&commit) {
                stack.extend(self.guarded_parents(commit)?);
            }
        }
        if held.is_empty() {
            return Ok(vec![None]);
        }
        Ok(held.into_iter().map(Some).collect())
    }

    /// The first start of `starts` from which `to` is not one legal step.
    fn refused_start(&self, starts: &[Option<String>], to: &str) -> Option<(String, &'static str)> {
        starts.iter().find_map(|from| {
            step_allowed(self.kind, from.as_deref(), to)
                .err()
                .map(|reason| {
                    (
                        from.clone()
                            .unwrap_or_else(|| created(self.kind).to_string()),
                        reason,
                    )
                })
        })
    }

    /// Every illegal step of `base..head`, judged per commit and parent.
    fn range(&mut self) -> Result<Vec<String>, Unreadable> {
        let commits = self.index.commits.clone();
        let mut problems = Vec::new();
        for commit in commits {
            let parents = self.guarded_parents(commit)?;
            for (index, parent) in parents.iter().enumerate() {
                if self.blob(commit)? == self.blob(*parent)? {
                    continue;
                }
                if !self.step(commit, index)? {
                    let to = self.status(commit)?.unwrap_or_default();
                    let starts = self.starts(*parent)?;
                    let (from, reason) = self.refused_start(&starts, &to).unwrap_or_else(|| {
                        let from = starts.first().cloned().flatten();
                        (
                            from.unwrap_or_else(|| created(self.kind).to_string()),
                            "not a legal step",
                        )
                    });
                    problems.push(format!(
                        "status {from} -> {to} is refused at commit {} (from parent {}): {reason}",
                        short(commit),
                        short(*parent)
                    ));
                }
            }
        }
        Ok(problems)
    }

    /// Whether `commit`'s change from its parent `index` is legal: one legal
    /// step, or, for a merge, the other side's chain of legal steps.
    fn step(&mut self, commit: Oid, index: usize) -> Result<bool, Unreadable> {
        if let Some(known) = self.steps.get(&(commit, index)) {
            return Ok(*known);
        }
        if !self.open.insert((commit, index)) {
            return Ok(false);
        }
        let judged = self.judge_step(commit, index);
        self.open.remove(&(commit, index));
        let legal = judged?;
        self.steps.insert((commit, index), legal);
        Ok(legal)
    }

    fn judge_step(&mut self, commit: Oid, index: usize) -> Result<bool, Unreadable> {
        let parents = self.guarded_parents(commit)?;
        let parent = parents[index];
        // A deletion is no status step; the record rules judge it.
        let Some(to) = self.status(commit)? else {
            return Ok(true);
        };
        let starts = self.starts(parent)?;
        if self.refused_start(&starts, &to).is_none() {
            return Ok(true);
        }
        for (other, side) in parents.iter().enumerate() {
            if other == index || self.status(*side)?.as_deref() != Some(to.as_str()) {
                continue;
            }
            if self.side_chain(parent, *side)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the merge of `side` into `ours` brought its status by legal
    /// steps: `side`'s first-parent chain, back to the first commit `ours`
    /// already contains, is legal step by step, and `ours` still holds that
    /// commit's status, so its own side did not change it.
    fn side_chain(&mut self, ours: Oid, side: Oid) -> Result<bool, Unreadable> {
        let mut chain = Vec::new();
        let mut point = side;
        loop {
            let reached = self.index.descendant_of(ours, point)?;
            if reached {
                break;
            }
            chain.push(point);
            let parents = self.guarded_parents(point)?;
            let Some(first) = parents.first() else {
                return Ok(false);
            };
            point = *first;
        }
        if self.status(point)? != self.status(ours)? {
            return Ok(false);
        }
        for step in chain {
            let first_parent = self.guarded_parents(step)?[0];
            if self.blob(step)? == self.blob(first_parent)? {
                continue;
            }
            if !self.step(step, 0)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const PATH: &str = "project-management/tasks/TSK-001.md";

    fn git(root: &Path, args: &[&str]) -> String {
        let out = crate::git::command()
            .arg("-C")
            .arg(root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.test")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.test")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn record(status: &str) -> String {
        format!(
            "---\nid: TSK-001\nepic_id: null\nstandalone_reason: unit\nintegration_target: main\ntitle: unit\nstatus: {status}\nwork_type: fix\nspecs: []\ndepends_on: []\ncreated: 2026-11-01\n---\n\n## Description\nUnit.\n"
        )
    }

    /// Commit TSK-001 at `status` (or `text` verbatim) and return the commit.
    fn at(root: &Path, status: &str) -> Oid {
        let text = if status.contains('\n') {
            status.to_string()
        } else {
            record(status)
        };
        let path = root.join(PATH);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "chore: step", "--allow-empty"]);
        Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap()
    }

    fn repo(first: &str) -> (tempfile::TempDir, Oid) {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-qb", "main"]);
        let base = at(dir.path(), first);
        (dir, base)
    }

    fn steps(root: &Path, base: Oid, head: Oid) -> Steps {
        let repo = Repository::open(root).unwrap();
        judge(&repo, base, head, RecordKind::Task, "TSK-001")
    }

    #[test]
    fn a_chain_of_legal_steps_is_proven_and_a_direct_illegal_step_is_refused() {
        let (dir, base) = repo("blocked");
        at(dir.path(), "todo");
        let head = at(dir.path(), "complete");
        let judged = steps(dir.path(), base, head);
        assert!(judged.proven && judged.problems.is_empty(), "{judged:?}");

        let (dir, base) = repo("blocked");
        let head = at(dir.path(), "complete");
        let judged = steps(dir.path(), base, head);
        assert!(!judged.proven);
        assert!(
            judged.problems[0].contains("status blocked -> complete is refused at commit")
                && judged.problems[0].contains("unblock to todo before completing"),
            "{judged:?}"
        );
    }

    #[test]
    fn a_terminal_status_left_inside_the_range_is_refused() {
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        let head = at(dir.path(), "todo");
        let judged = steps(dir.path(), base, head);
        assert_eq!(judged.problems.len(), 1, "{judged:?}");
        assert!(
            judged.problems[0].contains("a cancelled task is terminal"),
            "{judged:?}"
        );
    }

    /// A merge that takes the other side's status is judged by that side's
    /// first-parent chain; a nested merge on that chain is judged the same
    /// way. A merge that revives a cancellation from the unchanged side is
    /// refused.
    #[test]
    fn a_merge_is_judged_by_the_chain_it_takes() {
        let (dir, base) = repo("blocked");
        let root = dir.path();
        git(root, &["switch", "-qc", "side"]);
        at(root, "todo");
        at(root, "complete");
        // The side lands on `main` by a merge, as a pull request does.
        git(root, &["switch", "-qc", "target", &base.to_string()]);
        git(
            root,
            &[
                "merge",
                "-q",
                "--no-ff",
                "side",
                "-m",
                "merge: land the side",
            ],
        );
        // A line still at `blocked` takes the target in one merge.
        git(root, &["switch", "-qc", "line", &base.to_string()]);
        at(root, &(record("blocked") + "\nLine note.\n"));
        let line = Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap();
        git(
            root,
            &[
                "merge",
                "-q",
                "--no-ff",
                "target",
                "-X",
                "theirs",
                "-m",
                "merge: sync",
            ],
        );
        let head = Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap();
        let judged = steps(root, line, head);
        assert!(judged.problems.is_empty(), "{judged:?}");

        // A cancellation on one side, revived by taking the other side's todo.
        let (dir, base) = repo("todo");
        let root = dir.path();
        git(root, &["switch", "-qc", "side"]);
        at(root, "cancelled");
        git(root, &["switch", "-q", "main"]);
        std::fs::write(root.join("other.txt"), "x\n").unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "chore: other"]);
        git(root, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
        std::fs::write(root.join(PATH), record("todo")).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "merge: revive"]);
        let head = Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap();
        let judged = steps(root, base, head);
        assert!(
            judged
                .problems
                .iter()
                .any(|p| p.contains("status cancelled -> todo is refused")),
            "{judged:?}"
        );
    }

    #[test]
    fn unreadable_history_refuses_with_its_cause_and_remedy() {
        // A shallow boundary inside the range.
        let (dir, base) = repo("todo");
        let middle = at(dir.path(), "blocked");
        let head = at(dir.path(), "todo");
        std::fs::write(dir.path().join(".git/shallow"), format!("{middle}\n")).unwrap();
        let judged = steps(dir.path(), base, head);
        assert!(!judged.proven);
        assert!(
            judged.problems[0].starts_with("status history cannot be read (shallow history):"),
            "{judged:?}"
        );
        assert!(remedy_for(&judged.problems[0])
            .unwrap()
            .contains("git fetch --unshallow"));

        // An unparsable version.
        let (dir, base) = repo("todo");
        at(dir.path(), "not a record\n");
        let head = at(dir.path(), "todo");
        let judged = steps(dir.path(), base, head);
        assert!(
            judged.problems[0].contains("(unparsable record)"),
            "{judged:?}"
        );
        let remedy = remedy_for(&judged.problems[0]).unwrap();
        assert!(remedy.contains("a fetch does not repair it") && !remedy.contains("--unshallow"));

        // A missing blob.
        let (dir, base) = repo("todo");
        let middle = at(dir.path(), "blocked");
        let head = at(dir.path(), "todo");
        let blob = git(dir.path(), &["rev-parse", &format!("{middle}:{PATH}")]);
        std::fs::remove_file(dir.path().join(format!(
            ".git/objects/{}/{}",
            &blob[..2],
            &blob[2..]
        )))
        .unwrap();
        let judged = steps(dir.path(), base, head);
        assert!(
            judged.problems[0].contains("(missing object)"),
            "{judged:?}"
        );
        assert!(remedy_for(&judged.problems[0])
            .unwrap()
            .contains("git fetch"));

        assert!(remedy_for("status todo -> complete is refused").is_none());
    }

    #[test]
    fn a_record_absent_at_a_parent_is_a_creation_not_unreadable_history() {
        let (dir, base) = repo("todo");
        std::fs::remove_file(dir.path().join(PATH)).unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-qm", "chore: drop"]);
        let head = at(dir.path(), "cancelled");
        let judged = steps(dir.path(), base, head);
        assert!(judged.problems.is_empty(), "{judged:?}");
        // Absence is legal but never proves the endpoints' change.
        assert!(!judged.proven);
    }

    /// Commit the tree as it stands, with TSK-001 moved to `path` (or
    /// removed from every record path when `path` is `None`) at `status`.
    fn moved(root: &Path, path: Option<&str>, status: &str) -> Oid {
        for old in [PATH, EPIC_PATH, PARKED] {
            let _ = std::fs::remove_file(root.join(old));
        }
        let target = path.unwrap_or(PARKED);
        let file = root.join(target);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, record(status)).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "chore: move"]);
        Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap()
    }

    const EPIC_PATH: &str = "project-management/epics/EPC-001/tasks/TSK-001.md";
    const PARKED: &str = "notes/TSK-001.md";

    fn drop_record(root: &Path) -> Oid {
        std::fs::remove_file(root.join(PATH)).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "chore: drop"]);
        Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap()
    }

    fn terminal(judged: &Steps) -> bool {
        judged
            .problems
            .iter()
            .any(|problem| problem.contains("a cancelled task is terminal"))
    }

    /// A record that disappears and comes back is judged from the status it
    /// last held, wherever it went: a deletion, a move to another record
    /// path, or a park off the record paths (TSK-1036 review 01).
    #[test]
    fn a_record_that_comes_back_is_judged_from_its_last_status() {
        // Deleted, then recreated as todo.
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        drop_record(dir.path());
        let head = at(dir.path(), "todo");
        assert!(terminal(&steps(dir.path(), base, head)));

        // Blocked, cancelled, deleted, then todo.
        let (dir, base) = repo("blocked");
        at(dir.path(), "cancelled");
        drop_record(dir.path());
        let head = at(dir.path(), "todo");
        assert!(terminal(&steps(dir.path(), base, head)));

        // Moved to its epic's task path as todo.
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        let head = moved(dir.path(), Some(EPIC_PATH), "todo");
        let repo_at = Repository::open(dir.path()).unwrap();
        let judged = judge(&repo_at, base, head, RecordKind::Task, "TSK-001");
        assert!(terminal(&judged), "{judged:?}");

        // Parked off the record paths, then restored as todo.
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        moved(dir.path(), None, "cancelled");
        let head = moved(dir.path(), Some(PATH), "todo");
        assert!(terminal(&steps(dir.path(), base, head)));

        // Blocked, deleted, then complete: still one step too far.
        let (dir, base) = repo("blocked");
        drop_record(dir.path());
        let head = at(dir.path(), "complete");
        let judged = steps(dir.path(), base, head);
        assert!(
            judged
                .problems
                .iter()
                .any(|problem| problem.contains("unblock to todo before completing")),
            "{judged:?}"
        );

        // Controls: todo, deleted, then cancelled is legal; a legal move
        // between record paths keeps the walk legal.
        let (dir, base) = repo("todo");
        drop_record(dir.path());
        let head = at(dir.path(), "cancelled");
        assert!(steps(dir.path(), base, head).problems.is_empty());
        let (dir, base) = repo("blocked");
        at(dir.path(), "todo");
        let head = moved(dir.path(), Some(EPIC_PATH), "complete");
        let judged = judge(
            &repo_at_path(dir.path()),
            base,
            head,
            RecordKind::Task,
            "TSK-001",
        );
        assert!(judged.problems.is_empty(), "{judged:?}");
    }

    fn repo_at_path(root: &Path) -> Repository {
        Repository::open(root).unwrap()
    }

    /// The record is followed by its id at any case of the `.md` extension,
    /// and two files holding one id refuse as unreadable.
    #[test]
    fn the_record_is_followed_by_id_and_a_duplicate_refuses() {
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        std::fs::remove_file(dir.path().join(PATH)).unwrap();
        let upper = "project-management/tasks/TSK-001.MD";
        std::fs::write(dir.path().join(upper), record("todo")).unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-qm", "chore: case"]);
        let head = Oid::from_str(&git(dir.path(), &["rev-parse", "HEAD"])).unwrap();
        let judged = judge(
            &repo_at_path(dir.path()),
            base,
            head,
            RecordKind::Task,
            "TSK-001",
        );
        assert!(terminal(&judged), "{judged:?}");

        let (dir, base) = repo("todo");
        let second = dir.path().join(EPIC_PATH);
        std::fs::create_dir_all(second.parent().unwrap()).unwrap();
        std::fs::write(second, record("todo")).unwrap();
        let head = at(dir.path(), "complete");
        let judged = steps(dir.path(), base, head);
        assert!(
            judged.problems.len() == 1
                && judged.problems[0].starts_with(UNREADABLE)
                && judged.problems[0].contains("more than one record file"),
            "{judged:?}"
        );
    }

    /// The checkout's step starts from the status the record last held
    /// when `HEAD` dropped it.
    #[test]
    fn the_working_tree_step_starts_from_the_last_held_status() {
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        let tip = drop_record(dir.path());
        let repo = repo_at_path(dir.path());
        let starts = starts_at(&repo, base, tip, RecordKind::Task, "TSK-001").unwrap();
        assert_eq!(starts, vec![Some("cancelled".to_string())]);
        let fresh = starts_at(&repo, tip, tip, RecordKind::Task, "TSK-001").unwrap();
        assert_eq!(fresh, vec![None]);
    }

    /// Commit `files` (path, content) after removing every path in `drop`.
    fn commit_files(root: &Path, drop: &[&str], files: &[(&str, &str)]) -> Oid {
        for path in drop {
            std::fs::remove_file(root.join(path)).unwrap();
        }
        for (path, text) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "chore: files"]);
        Oid::from_str(&git(root, &["rev-parse", "HEAD"])).unwrap()
    }

    /// The record is the file whose frontmatter states the id, as the graph
    /// keys it, whatever the file is named; a file of another id is not it
    /// (TSK-1036 review 02).
    #[test]
    fn the_record_is_followed_by_its_stated_id() {
        const OTHER: &str = "project-management/tasks/TSK-002.md";
        // Cancelled only under another name, then restored as todo.
        let (dir, base) = repo("todo");
        commit_files(dir.path(), &[PATH], &[(OTHER, &record("cancelled"))]);
        let head = commit_files(dir.path(), &[OTHER], &[(PATH, &record("todo"))]);
        assert!(terminal(&steps(dir.path(), base, head)));

        // Cancelled, then moved to another name as todo.
        let (dir, base) = repo("todo");
        at(dir.path(), "cancelled");
        let head = commit_files(dir.path(), &[PATH], &[(OTHER, &record("todo"))]);
        assert!(terminal(&steps(dir.path(), base, head)));

        // A real TSK-002 beside TSK-001 is another record.
        let (dir, base) = repo("todo");
        let own = record("cancelled").replace("id: TSK-001", "id: TSK-002");
        commit_files(dir.path(), &[], &[(OTHER, &own)]);
        let head = at(dir.path(), "complete");
        let judged = steps(dir.path(), base, head);
        assert!(judged.proven && judged.problems.is_empty(), "{judged:?}");
    }

    /// A record directory whose name is not UTF-8 cannot be read, so the
    /// history refuses instead of reading the record as absent.
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_utf8_refuses() {
        use std::os::unix::ffi::OsStrExt;
        let (dir, base) = repo("todo");
        // Some file systems refuse such a name, so the tree is built from
        // objects: project-management/epics/EPC-\xff/tasks/TSK-001.md.
        let repo = repo_at_path(dir.path());
        let blob = repo.blob(record("cancelled").as_bytes()).unwrap();
        let mut tasks = repo.treebuilder(None).unwrap();
        tasks.insert("TSK-001.md", blob, 0o100_644).unwrap();
        let tasks = tasks.write().unwrap();
        let mut epic = repo.treebuilder(None).unwrap();
        epic.insert("tasks", tasks, 0o040_000).unwrap();
        let epic = epic.write().unwrap();
        let mut epics = repo.treebuilder(None).unwrap();
        let name = std::path::Path::new(std::ffi::OsStr::from_bytes(b"EPC-\xff"));
        epics.insert(name, epic, 0o040_000).unwrap();
        let epics = epics.write().unwrap();
        let mut management = repo.treebuilder(None).unwrap();
        management.insert("epics", epics, 0o040_000).unwrap();
        let management = management.write().unwrap();
        let mut root = repo.treebuilder(None).unwrap();
        root.insert("project-management", management, 0o040_000)
            .unwrap();
        let tree = repo.find_tree(root.write().unwrap()).unwrap();
        let signature = git2::Signature::now("t", "t@example.test").unwrap();
        let parent = repo.find_commit(base).unwrap();
        let hidden = repo
            .commit(
                None,
                &signature,
                &signature,
                "chore: hide",
                &tree,
                &[&parent],
            )
            .unwrap();
        git(dir.path(), &["reset", "-q", "--soft", &hidden.to_string()]);
        let head = at(dir.path(), "todo");
        let judged = steps(dir.path(), base, head);
        assert!(
            judged.problems.iter().any(|problem| {
                problem.starts_with(UNREADABLE) && problem.contains("is not UTF-8")
            }),
            "{judged:?}"
        );
    }

    /// Independent reference status-step judge that scans every commit's tree
    /// directly without `StatusIndex`'s `BaseSnapshot` or `TreeOverlay` caches,
    /// used to verify overlay parity in tests (TSK-1760 M3).
    fn reference_judge(
        repo: &Repository,
        base: Oid,
        head: Oid,
        kind: RecordKind,
        id: &str,
    ) -> Steps {
        let mut index = match StatusIndex::new(repo, base, head) {
            Ok(index) => index,
            Err(unreadable) => {
                return Steps {
                    problems: vec![unreadable.message()],
                    proven: false,
                };
            }
        };
        // Force the uncached `locate_direct` path so every commit walks its
        // record directories directly rather than reading `BaseSnapshot` or
        // `TreeOverlay`.
        index.base_snapshots.insert(kind, BaseKindState::Fallback);
        index.judge_record(kind, id)
    }

    /// TSK-1760 (M3): `StatusIndex` shares one revwalk, tree overlay cache,
    /// and blob parse cache across a batch of records while matching an
    /// independent direct tree-walk reference on legal chains, illegal steps,
    /// merge side-chains, reopens, and path moves.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn status_index_batch_matches_direct_reference_and_shares_blob_parses() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();

        let make_task = |id: &str, status: &str| {
            format!("---\nid: {id}\ntitle: {id}\nstatus: {status}\n---\n# {id}\n")
        };

        let write_tree = |entries: &[(String, String)]| -> Oid {
            let mut tasks = repo.treebuilder(None).unwrap();
            for (name, body) in entries {
                let blob = repo.blob(body.as_bytes()).unwrap();
                tasks.insert(name, blob, 0o100_644).unwrap();
            }
            let tasks_oid = tasks.write().unwrap();
            let mut pm = repo.treebuilder(None).unwrap();
            pm.insert("tasks", tasks_oid, 0o040_000).unwrap();
            let pm_oid = pm.write().unwrap();
            let mut root = repo.treebuilder(None).unwrap();
            root.insert("project-management", pm_oid, 0o040_000)
                .unwrap();
            root.write().unwrap()
        };

        let commit_tree = |tree_oid: Oid, parents: &[Oid], msg: &str| -> Oid {
            let tree = repo.find_tree(tree_oid).unwrap();
            let parent_commits: Vec<_> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let refs: Vec<&_> = parent_commits.iter().collect();
            repo.commit(None, &sig, &sig, msg, &tree, &refs).unwrap()
        };

        // Seed 40 existing complete tasks + 5 tracked test tasks at base.
        let mut state: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        for i in 1..=40 {
            let id = format!("TSK-{i:03}");
            state.insert(format!("{id}.md"), make_task(&id, "complete"));
        }
        state.insert("TSK-101.md".into(), make_task("TSK-101", "blocked")); // legal chain
        state.insert("TSK-102.md".into(), make_task("TSK-102", "blocked")); // illegal skip
        state.insert("TSK-103.md".into(), make_task("TSK-103", "blocked")); // merge side-chain
        state.insert("TSK-104.md".into(), make_task("TSK-104", "todo")); // cancelled then revived
        state.insert("TSK-105.md".into(), make_task("TSK-105", "blocked")); // moved path + legal complete

        let snapshot = |map: &std::collections::BTreeMap<String, String>| -> Vec<(String, String)> {
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        let base = commit_tree(write_tree(&snapshot(&state)), &[], "chore: base");

        // Side branch: legal chain for TSK-103 (blocked -> todo -> complete).
        let mut side_state = state.clone();
        side_state.insert("TSK-103.md".into(), make_task("TSK-103", "todo"));
        let side_1 = commit_tree(write_tree(&snapshot(&side_state)), &[base], "side: unblock");
        side_state.insert("TSK-103.md".into(), make_task("TSK-103", "complete"));
        let side_2 = commit_tree(
            write_tree(&snapshot(&side_state)),
            &[side_1],
            "side: complete",
        );

        // Mainline commits:
        // 1. TSK-101 blocked -> todo; TSK-104 todo -> cancelled; TSK-105 blocked -> todo
        state.insert("TSK-101.md".into(), make_task("TSK-101", "todo"));
        state.insert("TSK-104.md".into(), make_task("TSK-104", "cancelled"));
        state.insert("TSK-105.md".into(), make_task("TSK-105", "todo"));
        let c1 = commit_tree(write_tree(&snapshot(&state)), &[base], "step 1");

        // 2. Merge side_2 bringing TSK-103 complete.
        state.insert("TSK-103.md".into(), make_task("TSK-103", "complete"));
        let c2 = commit_tree(write_tree(&snapshot(&state)), &[c1, side_2], "merge side");

        // 3. TSK-101 todo -> complete; TSK-102 blocked -> complete (illegal);
        //    TSK-104 cancelled -> todo (illegal); TSK-105 moved filename + complete.
        state.insert("TSK-101.md".into(), make_task("TSK-101", "complete"));
        state.insert("TSK-102.md".into(), make_task("TSK-102", "complete"));
        state.insert("TSK-104.md".into(), make_task("TSK-104", "todo"));
        state.remove("TSK-105.md");
        state.insert("TSK-199.md".into(), make_task("TSK-105", "complete"));
        let head = commit_tree(write_tree(&snapshot(&state)), &[c2], "step 2");

        let mut index = StatusIndex::new(&repo, base, head).unwrap();
        let ids = ["TSK-101", "TSK-102", "TSK-103", "TSK-104", "TSK-105"];
        for id in ids {
            let direct = reference_judge(&repo, base, head, RecordKind::Task, id);
            let batched = index.judge_record(RecordKind::Task, id);
            assert_eq!(
                batched.proven, direct.proven,
                "{id}: proven mismatch ({batched:?} vs {direct:?})"
            );
            assert_eq!(batched.problems, direct.problems, "{id}: problems mismatch");
        }
        // Assert actual parse count directly (not just cache map size), and
        // prove re-judging the same batch triggers zero additional blob parses.
        let parses_after_batch = index.blob_parses;
        assert_eq!(
            parses_after_batch,
            index.parsed.len(),
            "every unique blob should be parsed once"
        );
        assert!(
            parses_after_batch <= 60,
            "expected shared blob_parses <= 60 across 5 records, got {parses_after_batch}"
        );

        // Legal chains pass, illegal ones fail, and second pass parses 0 blobs.
        assert!(index
            .judge_record(RecordKind::Task, "TSK-101")
            .problems
            .is_empty());
        assert!(!index
            .judge_record(RecordKind::Task, "TSK-102")
            .problems
            .is_empty());
        assert!(index
            .judge_record(RecordKind::Task, "TSK-103")
            .problems
            .is_empty());
        assert!(!index
            .judge_record(RecordKind::Task, "TSK-104")
            .problems
            .is_empty());
        let t105 = index.judge_record(RecordKind::Task, "TSK-105");
        assert!(
            t105.problems.is_empty(),
            "TSK-105 problems: {:?}",
            t105.problems
        );
        assert_eq!(
            index.blob_parses, parses_after_batch,
            "second pass over the same batch must perform zero new blob parses"
        );
    }

    /// A range whose commits each change more records reads each record
    /// directory once per overlay, never once per changed record, and still
    /// judges every record as the direct reference does. Before, every
    /// changed record re-read the whole tasks directory at every commit.
    #[test]
    fn overlay_reads_each_record_directory_once_per_commit() {
        const COMMITS: usize = 6;
        const PER_COMMIT: usize = 30;
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();
        let task = |id: &str, status: &str| {
            format!("---\nid: {id}\ntitle: {id}\nstatus: {status}\n---\n# {id}\n")
        };
        let commit = |state: &std::collections::BTreeMap<String, String>,
                      parents: &[Oid]|
         -> Oid {
            let mut tasks = repo.treebuilder(None).unwrap();
            for (name, body) in state {
                let blob = repo.blob(body.as_bytes()).unwrap();
                tasks.insert(name, blob, 0o100_644).unwrap();
            }
            let mut pm = repo.treebuilder(None).unwrap();
            pm.insert("tasks", tasks.write().unwrap(), 0o040_000)
                .unwrap();
            let mut root = repo.treebuilder(None).unwrap();
            root.insert("project-management", pm.write().unwrap(), 0o040_000)
                .unwrap();
            let tree = repo.find_tree(root.write().unwrap()).unwrap();
            let parents: Vec<_> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let parents: Vec<&_> = parents.iter().collect();
            repo.commit(None, &sig, &sig, "step", &tree, &parents)
                .unwrap()
        };
        let ids: Vec<String> = (1..=COMMITS * PER_COMMIT)
            .map(|n| format!("TSK-{n:03}"))
            .collect();
        let mut state: std::collections::BTreeMap<String, String> = ids
            .iter()
            .map(|id| (format!("{id}.md"), task(id, "blocked")))
            .collect();
        let base = commit(&state, &[]);
        let mut head = base;
        for chunk in ids.chunks(PER_COMMIT) {
            for id in chunk {
                state.insert(format!("{id}.md"), task(id, "todo"));
            }
            head = commit(&state, &[head]);
        }

        let mut index = StatusIndex::new(&repo, base, head).unwrap();
        for id in &ids {
            let batched = index.judge_record(RecordKind::Task, id);
            let direct = reference_judge(&repo, base, head, RecordKind::Task, id);
            assert_eq!(batched.proven, direct.proven, "{id}");
            assert_eq!(batched.problems, direct.problems, "{id}");
        }
        // The k-th commit's overlay holds k * PER_COMMIT changed records:
        // 630 entries in all, read from one tasks directory per commit.
        assert_eq!(
            index.dir_reads, COMMITS,
            "each commit's overlay reads its tasks directory once"
        );
    }

    /// TSK-1760 (M1): a historical tree entry carrying an odd blob mode
    /// (such as `100664`, group-writable) is classified via `ObjectType::Blob`
    /// without calling `DiffFile::mode()`, never panics, and is not silently
    /// dropped by `TreeOverlay`.
    #[test]
    fn overlay_handles_odd_blob_mode_100664_without_dropping_or_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();

        let blocked_blob = repo.blob(record("blocked").as_bytes()).unwrap();
        let complete_blob = repo.blob(record("complete").as_bytes()).unwrap();

        let commit_with_tasks_tree = |tasks_oid: Oid, parents: &[Oid], msg: &str| -> Oid {
            let mut pm = repo.treebuilder(None).unwrap();
            pm.insert("tasks", tasks_oid, 0o040_000).unwrap();
            let pm_oid = pm.write().unwrap();
            let mut root = repo.treebuilder(None).unwrap();
            root.insert("project-management", pm_oid, 0o040_000)
                .unwrap();
            let tree = repo.find_tree(root.write().unwrap()).unwrap();
            let ps: Vec<_> = parents
                .iter()
                .map(|oid| repo.find_commit(*oid).unwrap())
                .collect();
            let refs: Vec<&_> = ps.iter().collect();
            repo.commit(None, &sig, &sig, msg, &tree, &refs).unwrap()
        };

        let mut base_tasks = repo.treebuilder(None).unwrap();
        base_tasks
            .insert("TSK-001.md", blocked_blob, 0o100_644)
            .unwrap();
        let base = commit_with_tasks_tree(base_tasks.write().unwrap(), &[], "base blocked");

        // Craft a raw Git tree object with legacy mode 100664 for TSK-001.md.
        let mut raw_tree = Vec::new();
        raw_tree.extend_from_slice(b"100664 TSK-001.md\0");
        raw_tree.extend_from_slice(complete_blob.as_bytes());
        let odd_tasks_oid = repo
            .odb()
            .unwrap()
            .write(git2::ObjectType::Tree, &raw_tree)
            .unwrap();
        let head = commit_with_tasks_tree(odd_tasks_oid, &[base], "illegal skip with 100664 mode");

        let direct = reference_judge(&repo, base, head, RecordKind::Task, "TSK-001");
        let indexed = judge(&repo, base, head, RecordKind::Task, "TSK-001");
        assert_eq!(indexed.proven, direct.proven);
        assert_eq!(indexed.problems, direct.problems);
        assert!(
            indexed
                .problems
                .iter()
                .any(|p| p.contains("blocked -> complete")),
            "100664 blob must not be dropped; expected blocked -> complete refusal, got {indexed:?}"
        );
    }
}
