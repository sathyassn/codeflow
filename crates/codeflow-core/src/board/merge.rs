//! Find each task's merge on `main` from Git alone (ADR-0108 point 6).
//!
//! One pass over the first-parent history of `main` builds one index for
//! every task. For each first-parent commit `F`, the commits that `F`
//! brought into `main` (reachable from `F` and not from its first parent)
//! are attributed to `F`. A commit counts for a task only by these rules:
//!
//! - `merge_subject`: a merge whose subject names its source branch, and
//!   that branch is `<work prefix>/TSK-NNN-<slug>` (a `plan/` branch does
//!   not count, nor does a merge of `main` into a task branch);
//! - `squash_subject`: a commit subject that ends with `(TSK-NNN)`,
//!   optionally followed by ` (#N)`;
//! - `line_merge`: either rule above, met by a commit that `F` brought in
//!   rather than by `F` itself (the task reached a line, then `main`);
//! - `branch_tip` and `reviewed_commit`: a given commit that some `F`
//!   brought in, and that is not itself on the first-parent history.
//!
//! A task number anywhere else in a message does not count. The first
//! (oldest) `F` that proves a task is its merge. Two things take a match
//! away again:
//!
//! - a landing whose work changes only files under `project-management/`
//!   proves no work (`records_merge`);
//! - a revert (`This reverts commit <oid>`) of the landing or of the
//!   matched commit takes the proof away, a revert of that revert gives it
//!   back, and a later landing that matches is the new merge.
//!
//! Such a task is `NotProven`, which reads as not found on `main`. Walks go through
//! `workgraph::history`, which refuses grafts, replace refs and a shallow
//! boundary; a refusal makes the index incomplete, so a task without a
//! match is then `unknown`, never `not_found`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use git2::{Oid, Repository};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::model::ReasonKey;
use crate::workgraph::history;

/// How a merge was found. The names are part of `board/v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundBy {
    BranchTip,
    MergeSubject,
    SquashSubject,
    LineMerge,
    ReviewedCommit,
    HostPr,
}

impl FoundBy {
    /// The name used in `board/v1`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BranchTip => "branch_tip",
            Self::MergeSubject => "merge_subject",
            Self::SquashSubject => "squash_subject",
            Self::LineMerge => "line_merge",
            Self::ReviewedCommit => "reviewed_commit",
            Self::HostPr => "host_pr",
        }
    }
}

/// A task's merge on `main`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeOnMain {
    /// The first-parent commit of `main` that brought the work in.
    pub commit: String,
    /// Its committer time, RFC 3339 UTC.
    pub time: String,
    pub found_by: FoundBy,
    /// The pull request number its subject names, when it names one.
    pub pr: Option<u64>,
    /// The commit whose subject or identity matched, when it is not `commit`.
    pub witness: Option<String>,
}

/// The answer for one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found(MergeOnMain),
    /// The whole history was read and nothing matched.
    NotFound,
    /// The whole history was read, and what matched proves no work: it was
    /// reverted (`no_merge`), or it changes only records (`records_merge`).
    /// It reads as not found on `main`.
    NotProven {
        key: ReasonKey,
        detail: String,
    },
    /// The history could not be read in full; the reason is given.
    Unknown(String),
}

/// Work prefixes a task branch may carry (the conventional types less `plan`).
const WORK_PREFIXES: &[&str] = &[
    "task",
    "feat",
    "fix",
    "docs",
    "refactor",
    "test",
    "chore",
    "ci",
    "hotfix",
    "spike",
    "experiment",
];

static PULL_REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^Merge pull request #(\d+) from [^/\s]+/(\S+)$").expect("static pattern")
});
static MERGE_BRANCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^Merge (?:remote-tracking )?branch '(?:origin/)?([^']+)'(?: into (\S+))?$")
        .expect("static pattern")
});
static SQUASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\((TSK-\d+)\)(?: \(#(\d+)\))?$").expect("static pattern"));
static PR_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" \(#(\d+)\)$").expect("static pattern"));
static TASK_BRANCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z]+)/(TSK-\d+)(?:-|$)").expect("static pattern"));
static REVERTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^This reverts commit ([0-9a-f]{40})\b").expect("static pattern")
});

/// The commit a message says it reverts, by the text `git revert` writes.
#[must_use]
pub fn reverted_commit(message: &[u8]) -> Option<Oid> {
    let text = String::from_utf8_lossy(message);
    let found = REVERTS.captures(&text)?;
    Oid::from_str(&found[1]).ok()
}

/// Whether the tree diff from `old` to `new` touches no file outside
/// `project-management/` (including an empty diff).
fn diff_only_records(
    repo: &Repository,
    old: &git2::Tree<'_>,
    new: &git2::Tree<'_>,
) -> Result<bool, git2::Error> {
    let diff = repo.diff_tree_to_tree(Some(old), Some(new), None)?;
    Ok(diff.deltas().all(|delta| {
        [delta.old_file().path(), delta.new_file().path()]
            .into_iter()
            .flatten()
            .all(|path| path.starts_with("project-management"))
    }))
}

/// Whether `commit` changes, against its first parent, at least one file
/// and only files under `project-management/`. A commit without a parent
/// changes more than records. An error means it could not be read.
///
/// # Errors
/// When the commit, its parent or their trees cannot be read.
pub fn changes_only_records(repo: &Repository, commit: Oid) -> Result<bool, git2::Error> {
    let commit = repo.find_commit(commit)?;
    let parents = history::parents(repo, &commit)?;
    let Some(first) = parents.first() else {
        return Ok(false);
    };
    let old = repo.find_commit(*first)?.tree()?;
    let diff = repo.diff_tree_to_tree(Some(&old), Some(&commit.tree()?), None)?;
    Ok(diff.deltas().len() > 0
        && diff.deltas().all(|delta| {
            [delta.old_file().path(), delta.new_file().path()]
                .into_iter()
                .flatten()
                .all(|path| path.starts_with("project-management"))
        }))
}

/// The task a branch name carries, by the rule of `merge_subject`.
#[must_use]
pub fn task_of_branch(branch: &str) -> Option<String> {
    let found = TASK_BRANCH.captures(branch)?;
    WORK_PREFIXES
        .contains(&&found[1])
        .then(|| found[2].to_string())
}

/// The task a branch name carries, read from its bytes by the rule of
/// [`task_of_branch`]: `<prefix>/TSK-<digits>`, then `-` or the end. The
/// rule is ASCII, so a name that is not UTF-8 after it still carries its
/// task, and a byte that is not `-` right after the digits carries none.
#[must_use]
pub fn task_of_branch_name(branch: &crate::git::GitName) -> Option<String> {
    let bytes = branch.bytes();
    let slash = bytes.iter().position(|byte| *byte == b'/')?;
    if !WORK_PREFIXES
        .iter()
        .any(|prefix| prefix.as_bytes() == &bytes[..slash])
    {
        return None;
    }
    let digits = bytes[slash + 1..].strip_prefix(b"TSK-")?;
    let count = digits
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if count == 0 || !matches!(digits.get(count), None | Some(b'-')) {
        return None;
    }
    let number: String = digits[..count]
        .iter()
        .map(|digit| char::from(*digit))
        .collect();
    Some(format!("TSK-{number}"))
}

/// The source branch a merge subject names, and the pull request number.
/// A merge of `main` (or any branch) *into* a task branch names `main` as
/// its source, so it yields no task.
#[must_use]
pub fn merge_source(subject: &str) -> Option<(String, Option<u64>)> {
    if let Some(found) = PULL_REQUEST.captures(subject) {
        return Some((found[2].to_string(), found[1].parse().ok()));
    }
    MERGE_BRANCH
        .captures(subject)
        .map(|found| (found[1].to_string(), None))
}

/// The task and pull request number a squash subject names.
#[must_use]
pub fn squash_task(subject: &str) -> Option<(String, Option<u64>)> {
    let found = SQUASH.captures(subject)?;
    Some((
        found[1].to_string(),
        found.get(2).and_then(|m| m.as_str().parse().ok()),
    ))
}

fn first_line(message: &[u8]) -> String {
    let text = String::from_utf8_lossy(message);
    text.lines()
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_string()
}

fn pr_of(subject: &str) -> Option<u64> {
    merge_source(subject)
        .and_then(|(_, pr)| pr)
        .or_else(|| PR_SUFFIX.captures(subject).and_then(|m| m[1].parse().ok()))
}

struct Landing {
    commit: Oid,
    time: i64,
    pr: Option<u64>,
}

/// The index over `main`.
pub struct MergeIndex {
    by_task: BTreeMap<String, MergeOnMain>,
    task_landings: BTreeMap<String, Vec<MergeOnMain>>,
    /// Commit brought in -> the first-parent commit that brought it.
    brought_by: HashMap<Oid, usize>,
    landings: Vec<Landing>,
    first_parent: HashSet<Oid>,
    /// Task -> why what matched it proves no work, while nothing proves it.
    unproven: BTreeMap<String, (ReasonKey, String)>,
    /// Revert commit -> the proofs it took away, given back by a revert of it.
    taken: HashMap<Oid, Vec<(String, MergeOnMain)>>,
    /// Reverted commit -> its revert, while no revert of the revert follows.
    reverted: HashMap<Oid, Oid>,
    /// The first revert of a commit, even if a later change restored it.
    first_reverts: HashMap<Oid, Oid>,
    /// Why the index is incomplete, when it is.
    incomplete: Option<String>,
}

impl MergeIndex {
    /// Build the index from `main_tip`. Never fails: a refused read makes
    /// the index incomplete and keeps what was found before it.
    #[must_use]
    pub fn build(repo: &Repository, main_tip: Oid) -> Self {
        let mut index = Self {
            by_task: BTreeMap::new(),
            task_landings: BTreeMap::new(),
            brought_by: HashMap::new(),
            landings: Vec::new(),
            first_parent: HashSet::new(),
            unproven: BTreeMap::new(),
            taken: HashMap::new(),
            reverted: HashMap::new(),
            first_reverts: HashMap::new(),
            incomplete: None,
        };
        if let Err(error) = index.fill(repo, main_tip) {
            // A fixed reason: Git's message can hold a path outside the
            // repository.
            index.incomplete = Some(format!(
                "the history of main cannot be read in full: {}",
                super::git_reason(&error)
            ));
        }
        index
    }

    fn fill(&mut self, repo: &Repository, main_tip: Oid) -> Result<(), git2::Error> {
        // Oldest first, so the first proof of a task is its merge.
        let mut chain = Vec::new();
        let mut walk = history::revwalk(repo)?;
        walk.push(main_tip)?;
        walk.simplify_first_parent()?;
        for oid in walk {
            chain.push(oid?);
        }
        chain.reverse();
        self.first_parent.extend(chain.iter().copied());
        for (position, &landing) in chain.iter().enumerate() {
            let commit = repo.find_commit(landing)?;
            let subject = first_line(commit.message_bytes());
            self.landings.push(Landing {
                commit: landing,
                time: commit.committer().when().seconds(),
                pr: pr_of(&subject),
            });
            // A commit that `F` brought in counts as `line_merge` when `F`
            // merged an integration line, else as a commit of the merged
            // branch (`merge_subject`, with the commit as witness).
            let from_line = merge_source(&subject)
                .is_some_and(|(branch, _)| branch.starts_with("integration/"));
            let indirect = if from_line {
                FoundBy::LineMerge
            } else {
                FoundBy::MergeSubject
            };
            let mut brought = history::revwalk(repo)?;
            brought.push(landing)?;
            let parents = history::parents(repo, &commit)?;
            if let Some(first) = parents.first() {
                brought.hide(*first)?;
            }
            // In the order of ancestry, parents first: a commit and its
            // revert in one landing are seen as they happened, so the revert
            // always takes away a proof the commit gave, whatever the times.
            brought.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)?;
            for oid in brought {
                let oid = oid?;
                self.brought_by.entry(oid).or_insert(position);
                let inner = repo.find_commit(oid)?;
                let inner_subject = first_line(inner.message_bytes());
                let direct = oid == landing;
                // Parents go through the guarded reader (history_read_scan).
                let is_merge = history::parents(repo, &inner)?.len() > 1;
                if is_merge {
                    if let Some(task) =
                        merge_source(&inner_subject).and_then(|(branch, _)| task_of_branch(&branch))
                    {
                        let rule = if direct {
                            FoundBy::MergeSubject
                        } else {
                            indirect
                        };
                        self.record(repo, &task, position, rule, (!direct).then_some(oid))?;
                    }
                } else if let Some((task, _)) = squash_task(&inner_subject) {
                    let rule = if direct {
                        FoundBy::SquashSubject
                    } else {
                        indirect
                    };
                    self.record(repo, &task, position, rule, (!direct).then_some(oid))?;
                }
                if let Some(target) = reverted_commit(inner.message_bytes()) {
                    self.revert(oid, target, position);
                }
            }
        }
        Ok(())
    }

    /// The merge on `main` that the landing at `position` is.
    fn merge_at(&self, position: usize, found_by: FoundBy, witness: Option<Oid>) -> MergeOnMain {
        let landing = &self.landings[position];
        MergeOnMain {
            commit: landing.commit.to_string(),
            time: crate::registry::rfc3339_from_epoch_secs(
                u64::try_from(landing.time).unwrap_or_default(),
            ),
            found_by,
            pr: landing.pr,
            witness: witness.map(|oid| oid.to_string()),
        }
    }

    fn record(
        &mut self,
        repo: &Repository,
        task: &str,
        position: usize,
        rule: FoundBy,
        witness: Option<Oid>,
    ) -> Result<(), git2::Error> {
        // The work is the matched commit when the landing brought it in,
        // else the landing itself.
        let work = witness.unwrap_or(self.landings[position].commit);
        if changes_only_records(repo, work)? {
            if self.by_task.contains_key(task) {
                return Ok(());
            }
            self.unproven.insert(
                task.to_string(),
                (
                    ReasonKey::RecordsMerge,
                    format!(
                        "{} at {} changes only files under project-management/, so it proves no work",
                        rule.as_str(),
                        self.landings[position].commit
                    ),
                ),
            );
            return Ok(());
        }
        self.unproven.remove(task);
        let proof = self.merge_at(position, rule, witness);
        self.task_landings
            .entry(task.to_string())
            .or_default()
            .push(proof.clone());
        self.by_task.entry(task.to_string()).or_insert(proof);
        Ok(())
    }

    /// `revert`, brought in at `position`, reverts `target`. It takes away
    /// every proof that `target` is the landing or the matched commit of.
    /// When `target` is itself a revert, the proofs it took come back, at
    /// this landing.
    fn revert(&mut self, revert: Oid, target: Oid, position: usize) {
        self.first_reverts.entry(target).or_insert(revert);
        if let Some(restored) = self.taken.remove(&target) {
            self.reverted.retain(|_, by| *by != target);
            for (task, proof) in restored {
                if self.by_task.contains_key(&task) {
                    continue;
                }
                self.unproven.remove(&task);
                let back = self.merge_at(position, proof.found_by, Some(revert));
                self.by_task.insert(task, back);
            }
            return;
        }
        let target_text = target.to_string();
        let hit: Vec<String> = self
            .by_task
            .iter()
            .filter(|(_, proof)| {
                proof.commit == target_text
                    || proof.witness.as_deref() == Some(target_text.as_str())
            })
            .map(|(task, _)| task.clone())
            .collect();
        let mut taken = Vec::new();
        for task in hit {
            if let Some(proof) = self.by_task.remove(&task) {
                self.unproven.insert(
                    task.clone(),
                    (
                        ReasonKey::NoMerge,
                        format!(
                            "the merge {} was reverted by {revert}, and no later merge brings the work back",
                            proof.commit
                        ),
                    ),
                );
                taken.push((task, proof));
            }
        }
        self.reverted.insert(target, revert);
        self.taken.insert(revert, taken);
    }

    /// Whether the whole history of `main` was read.
    #[must_use]
    pub fn incomplete(&self) -> Option<&str> {
        self.incomplete.as_deref()
    }

    /// The commit of `main` that reverted `oid`, while no revert of that
    /// revert follows.
    #[must_use]
    pub fn reverted_by(&self, oid: Oid) -> Option<Oid> {
        self.reverted.get(&oid).copied()
    }

    /// A revert invalidates closure evidence for the original result.
    /// Bringing it back requires proof for a new landing.
    #[must_use]
    pub fn first_revert_of(&self, oid: Oid) -> Option<Oid> {
        self.first_reverts.get(&oid).copied()
    }

    /// Whether `oid` sits on the first-parent history of `main`.
    #[must_use]
    pub fn on_first_parent(&self, oid: Oid) -> bool {
        self.first_parent.contains(&oid)
    }

    /// The merge on `main` that a commit on the first-parent history is,
    /// with `found_by`, for the host rule. `None` when `oid` is not on the
    /// first-parent history read here (for example, not fetched yet). Each
    /// first-parent commit is in `brought_by` at its own position, since
    /// the walk of what it brought starts at itself. `None` too when a
    /// later commit reverted it.
    #[must_use]
    pub fn landing(&self, oid: Oid, found_by: FoundBy) -> Option<MergeOnMain> {
        if !self.first_parent.contains(&oid) || self.reverted.contains_key(&oid) {
            return None;
        }
        Some(self.merge_at(*self.brought_by.get(&oid)?, found_by, None))
    }

    /// Whether the matched commit `oid` (brought in at `position` by `landing`)
    /// proves no work outside `project-management/`.
    ///
    /// Walks `oid`'s own first-parent chain while staying inside the commits
    /// brought by `landing` (stopping at `main`'s first-parent history, an
    /// earlier landing, or a strict ancestor squashed for another task). Merge
    /// commits on that chain are skipped, because a branch tip that merged an
    /// integration line or `main` carries the other parent's product files in
    /// its first-parent diff. Returns `Ok(true)` (`records_merge`) unless a
    /// non-merge commit on that chain changes a file outside
    /// `project-management/`, or `landing` itself changes only records.
    fn work_only_records(
        &self,
        repo: &Repository,
        task: &str,
        oid: Oid,
        position: usize,
        landing: Oid,
    ) -> Result<bool, git2::Error> {
        if changes_only_records(repo, landing)? {
            return Ok(true);
        }
        let mut current = oid;
        loop {
            if self.first_parent.contains(&current)
                || self.brought_by.get(&current) != Some(&position)
            {
                return Ok(true);
            }
            let commit = repo.find_commit(current)?;
            let parents = history::parents(repo, &commit)?;
            let Some(&first) = parents.first() else {
                return Ok(false);
            };
            if parents.len() == 1 {
                if current != oid
                    && squash_task(&first_line(commit.message_bytes()))
                        .is_some_and(|(other, _)| other != task)
                {
                    return Ok(true);
                }
                let parent_tree = repo.find_commit(first)?.tree()?;
                if !diff_only_records(repo, &parent_tree, &commit.tree()?)? {
                    return Ok(false);
                }
            }
            current = first;
        }
    }

    /// The merge of a task, trying the subject rules, then the branch head,
    /// then the reviewed commit. `reviewed` must come from the task record
    /// on the commit of `main` read, never from a branch. A landing that a
    /// later commit reverted, or whose work changes only records, proves
    /// nothing.
    #[must_use]
    pub fn lookup(
        &self,
        repo: &Repository,
        task: &str,
        branch_head: Option<Oid>,
        reviewed: Option<Oid>,
    ) -> Lookup {
        if let Some(found) = self.by_task.get(task) {
            return Lookup::Found(found.clone());
        }
        let mut why_not = self.unproven.get(task).cloned();
        for (oid, rule) in [
            (branch_head, FoundBy::BranchTip),
            (reviewed, FoundBy::ReviewedCommit),
        ] {
            let Some(oid) = oid else { continue };
            if self.first_parent.contains(&oid) {
                continue; // no commits of its own: proves nothing
            }
            let Some(&position) = self.brought_by.get(&oid) else {
                continue;
            };
            let landing = self.landings[position].commit;
            if let Some(revert) = self
                .reverted
                .get(&landing)
                .or_else(|| self.reverted.get(&oid))
            {
                why_not = Some((
                    ReasonKey::NoMerge,
                    format!(
                        "{} at {landing} was reverted by {revert}, and no later merge brings the work back",
                        rule.as_str()
                    ),
                ));
                continue;
            }
            match self.work_only_records(repo, task, oid, position, landing) {
                Ok(true) => {
                    why_not = Some((
                        ReasonKey::RecordsMerge,
                        format!(
                            "{} at {landing} changes only files under project-management/, so it proves no work",
                            rule.as_str()
                        ),
                    ));
                }
                Ok(false) => return Lookup::Found(self.merge_at(position, rule, Some(oid))),
                Err(error) => {
                    return Lookup::Unknown(format!(
                        "the merge {landing} could not be read: {}",
                        super::git_reason(&error)
                    ))
                }
            }
        }
        match (&self.incomplete, why_not) {
            (Some(why), _) => Lookup::Unknown(why.clone()),
            (None, Some((key, detail))) => Lookup::NotProven { key, detail },
            (None, None) => Lookup::NotFound,
        }
    }

    /// Every task id a rule proves, for the count of `not_proven` tasks.
    pub fn proven_tasks(&self) -> impl Iterator<Item = &str> {
        self.by_task.keys().map(String::as_str)
    }

    /// Subject matches in landing order, including later attempts to land
    /// a reopened task. These are candidates for separate closure proof.
    #[must_use]
    pub fn task_landings(&self, task: &str) -> &[MergeOnMain] {
        self.task_landings.get(task).map_or(&[], Vec::as_slice)
    }

    /// The commit was brought in by this first-parent landing.
    #[must_use]
    pub fn brought_by(&self, commit: Oid, landing: Oid) -> bool {
        self.brought_by
            .get(&commit)
            .is_some_and(|position| self.landings[*position].commit == landing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_merge_of_a_task_branch_names_the_task() {
        let (branch, pr) =
            merge_source("Merge pull request #1059 from owner/task/TSK-1774-time-limits").unwrap();
        assert_eq!(pr, Some(1059));
        assert_eq!(task_of_branch(&branch).as_deref(), Some("TSK-1774"));
    }

    #[test]
    fn a_fix_branch_counts_and_a_plan_branch_does_not() {
        assert_eq!(
            task_of_branch("fix/TSK-1368-policy-check").as_deref(),
            Some("TSK-1368")
        );
        assert_eq!(task_of_branch("plan/TSK-1434-drop-dependency"), None);
        assert_eq!(task_of_branch("docs/public-plan-20261224"), None);
    }

    #[test]
    fn a_branch_name_is_read_from_its_bytes_by_the_same_rule() {
        use crate::git::GitName;
        for text in [
            "fix/TSK-1368-policy-check",
            "task/TSK-7",
            "plan/TSK-1434-drop-dependency",
            "docs/public-plan-20261224",
            "task/TSK-",
            "task/TSK-12x",
            "Task/TSK-12",
        ] {
            assert_eq!(
                task_of_branch_name(&GitName::from_text(text)),
                task_of_branch(text),
                "{text}"
            );
        }
        // Bytes that are not UTF-8 after the task still carry it; right
        // after the digits they carry none, as for any other character.
        assert_eq!(
            task_of_branch_name(&GitName::from_bytes(b"task/TSK-12-caf\xe9")).as_deref(),
            Some("TSK-12")
        );
        assert_eq!(
            task_of_branch_name(&GitName::from_bytes(b"task/TSK-12\xff")),
            None
        );
    }

    #[test]
    fn a_merge_of_main_into_a_task_branch_names_no_task() {
        for subject in [
            "Merge remote-tracking branch 'origin/main' into task/TSK-1370-any-family",
            "Merge commit '1f4e6f42c41a8b120324a760a75c99beaf6d5d11' into task/TSK-1321-plan",
            "Merge branch 'main' into task/TSK-1488-x",
            "chore(merge): take main 17510e9bd into TSK-1488",
        ] {
            let task = merge_source(subject).and_then(|(branch, _)| task_of_branch(&branch));
            assert_eq!(task, None, "{subject}");
        }
    }

    #[test]
    fn a_squash_subject_names_the_task_and_the_pull_request() {
        assert_eq!(
            squash_task("fix(guard): fix three Windows v4.1.0 RC test failures (TSK-1749) (#1030)"),
            Some(("TSK-1749".to_string(), Some(1030)))
        );
        assert_eq!(
            squash_task("feat(core): add the board export (TSK-1741)"),
            Some(("TSK-1741".to_string(), None))
        );
    }

    #[test]
    fn a_task_number_that_is_only_mentioned_does_not_count() {
        for subject in [
            "docs(records): mark TSK-1736 complete",
            "chore(records): merge the stricter TSK-1762 criteria",
            "fix(core): tracked separately under TSK-1750 (#1031)",
            "docs: see (TSK-1750) for the rest of it",
        ] {
            assert_eq!(squash_task(subject), None, "{subject}");
            let task = merge_source(subject).and_then(|(branch, _)| task_of_branch(&branch));
            assert_eq!(task, None, "{subject}");
        }
    }
}
