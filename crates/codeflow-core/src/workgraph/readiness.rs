//! Derived work state (SPC-013 R-27, R-40 to R-44, R-110): what is ready,
//! active, waiting, blocked and landed, computed from the records on each
//! target's tip and the branches git can see. Nothing here is written back;
//! `work next`, `work claim`, `status` and `orient` read the same answer, and
//! every verdict comes from the one readiness core that `work start` and CI
//! use ([`super::work_start`]).
//!
//! `work next` and `status` make no network call: they read the refs as last
//! fetched and name that snapshot. `work claim` fetches first.

use crate::workgraph::history;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use git2::{BranchType, Repository};

use super::deps::DependencyKind;
use super::first_mark::FirstMark;
use super::landings::Landings;
use super::work_start::record_kind_for_tree_path;
use super::work_start::{
    carried_task_id_name, parse_record, records_from_tree, validate_anchored_task, work_prefixes,
    work_suffix, work_suffix_name, NotReady, Record, RecordKind, WorkStartError,
};
use crate::git::GitName;

/// The derived state of one task in the new-claim context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// The core holds and no visible branch carries the task.
    Ready,
    /// A visible, unlanded branch carries the task: claimed (advisory).
    Active,
    /// The record is still open but a branch carrying the task has landed
    /// in its target with work beyond the record (TSK-1038). The core
    /// would hold, yet the task is finished, not startable: the record
    /// needs `codeflow task status`.
    Landed,
    /// `todo` with an unmet dependency or a spec not yet approved.
    Waiting,
    /// A Blocker, an awaiting selection or a closed epic.
    Blocked,
    /// The records do not hold together on the target tip.
    Invalid,
}

impl State {
    /// The key programs read: the `state` in `work next --json`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Active => "active",
            Self::Landed => "landed",
            Self::Waiting => "waiting",
            Self::Blocked => "blocked",
            Self::Invalid => "invalid",
        }
    }

    /// The label people read in text output, from [`crate::state_words`].
    #[must_use]
    pub fn label(self) -> &'static str {
        crate::state_words::label(self.as_str())
    }

    /// The cf-ui sign for this state.
    #[must_use]
    pub fn sign(self) -> crate::terminal::Sign {
        crate::state_words::sign_and_label(self.as_str()).0
    }

    /// The cf-ui terminal token (sign beside word) for this state.
    #[must_use]
    pub fn token(self, style: crate::terminal::Style) -> crate::terminal::Token {
        crate::terminal::state_token(self.as_str(), style)
    }

    /// Count-aware terminal token for this state: omits colour when `count == 0`.
    #[must_use]
    pub fn token_for_count(
        self,
        count: usize,
        style: crate::terminal::Style,
    ) -> crate::terminal::Token {
        crate::terminal::state_token_for_count(self.as_str(), count, style)
    }
}

/// One target tip a verdict was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The declared target (`main`, `integration/EPC-NNN-<slug>`).
    pub target: String,
    /// The ref read (`origin/main` or the local branch); `None` when the
    /// target resolves nowhere here.
    pub reference: Option<String>,
    /// The tip commit read.
    pub tip: Option<String>,
    /// Why the target could not be read, when it could not (a local branch
    /// diverged from its upstream).
    pub problem: Option<String>,
}

/// One open task and its derived state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub task_id: String,
    pub title: String,
    pub epic_id: Option<String>,
    pub target: String,
    pub state: State,
    /// Why it is not ready (empty when ready or active).
    pub reason: String,
    /// Visible, unlanded branches carrying the task id, in display form
    /// (`GitName::display`), for text output.
    pub branches: Vec<String>,
    /// Landed branches carrying the task id whose work reached the target
    /// beyond the task's own record, in display form. Set on a
    /// [`State::Landed`] entry; empty otherwise (TSK-1038).
    pub landed_branches: Vec<String>,
    /// The same landed branches as git stores them, for machine output.
    pub landed_branch_names: Vec<String>,
    /// The same branches as git stores them, for machine output: the exact
    /// text, or the display form for a name that is not valid UTF-8, which
    /// no text can hold exactly (TSK-388).
    pub branch_names: Vec<String>,
    /// Branches on unrelated remotes, reported as information rather than claims.
    pub informational_branches: Vec<String>,
    /// Open tasks (excluding invalid records and dependency cycles) that wait
    /// on this ready task directly or through others (`depends_on`). Set on
    /// `State::Ready` entries by [`backlog_for_next`]; `None` otherwise.
    pub waiting_tasks: Option<usize>,
    /// Where the task stands in the order inside the repository (TSK-1838).
    /// Filled by [`backlog_for_next`]; empty otherwise.
    pub order: Order,
}

/// The order facts of one task (TSK-1838). Read from records a person typed;
/// nothing here is ever written back into a record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Order {
    /// The place of the task's own feature: its epic's `place`.
    pub place: Option<u64>,
    /// For a ready task, the earlier place of an open task that waits on it,
    /// directly or through others, and whose it is.
    pub lifted: Option<LiftedPlace>,
    /// For a ready task, the winning `first` mark it carries: its own, or
    /// that of a marked task that needs it.
    pub first: Option<CarriedMark>,
}

impl Order {
    /// The place the task is ordered by: the lifted place, else its own.
    #[must_use]
    pub fn order_place(&self) -> Option<u64> {
        self.lifted
            .as_ref()
            .map(|lifted| lifted.place)
            .or(self.place)
    }
}

/// A place lent to a ready task by an open task that waits on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftedPlace {
    pub place: u64,
    /// The waiting task whose feature has this place.
    pub task_id: String,
    /// That task's epic.
    pub epic_id: Option<String>,
}

/// The winning mark as a ready task carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedMark {
    /// The marked task.
    pub task_id: String,
    pub mark: FirstMark,
}

/// The mark that counts in this repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkReport {
    /// The marked task.
    pub task_id: String,
    pub mark: FirstMark,
    /// The marked task's state.
    pub state: State,
    /// What the marked task, or a task it needs, waits on outside the
    /// records' task graph; the mark cannot lift these.
    pub outside: Vec<OutsideWait>,
    /// What decided that this mark counts: the newest a ready task can
    /// carry, or on equal times the later id in the repository's id order.
    pub decided: String,
}

/// One wait the mark cannot lift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideWait {
    pub task_id: String,
    pub reason: String,
}

/// A mark `work next` does not follow, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredMark {
    pub task_id: String,
    /// The mark, when it parses.
    pub mark: Option<FirstMark>,
    pub why: String,
}

/// Epic progress: counts of its tasks by status on the target tips.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpicProgress {
    pub total: usize,
    pub complete: usize,
    pub cancelled: usize,
}

/// The derived view of the whole backlog.
#[derive(Debug, Clone, Default)]
pub struct Backlog {
    pub snapshots: Vec<Snapshot>,
    /// When the refs were last fetched (`FETCH_HEAD`), if ever.
    pub fetched_at: Option<String>,
    /// Open tasks (not complete or cancelled), ready first.
    pub entries: Vec<Entry>,
    /// Task ids that two or more visible branches carry.
    pub conflicts: BTreeMap<String, Vec<String>>,
    /// Branches carrying a task id whose tip is in its target (landed).
    pub landed: Vec<String>,
    pub epics: BTreeMap<String, EpicProgress>,
    /// The `first` mark that counts (TSK-1838); set by [`backlog_for_next`].
    pub first: Option<MarkReport>,
    /// Marks on open tasks that do not count, with why.
    pub ignored_marks: Vec<IgnoredMark>,
    /// Records that could not be read and were left out of the list, each
    /// with where it was read and why (TSK-1838). The rest is still listed.
    pub skipped: Vec<SkippedRecord>,
}

/// Why a record whose file name is not UTF-8 is left out. 4.3.1 left such a
/// file out without a word, so it does not change the exit of `work next`.
pub const NAME_NOT_UTF8: &str = "the file name is not UTF-8, so the record is not read";

/// A record left out of the backlog because it cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedRecord {
    /// The record's path in the repository.
    pub path: String,
    /// Where it was read: `working tree` or the ref of a target tip.
    pub at: String,
    /// Why it cannot be read.
    pub reason: String,
    /// Set for a record in the working tree: the integration target it
    /// names is not known, so when no other record names that target, its
    /// tip is not read and the list may be incomplete for it.
    pub may_hide_target: bool,
}

impl Backlog {
    /// One line naming how many records were left out because they cannot
    /// be read, for `status` and `orient`; `None` when none was.
    #[must_use]
    pub fn skipped_line(&self) -> Option<String> {
        let count = self.skipped.len();
        (count > 0).then(|| {
            let noun = if count == 1 { "record" } else { "records" };
            format!(
                "left out: {count} {noun} that cannot be read; the list may be incomplete (`codeflow work next` names them)"
            )
        })
    }
}

impl Backlog {
    /// Entries in `state`.
    pub fn in_state(&self, state: State) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(move |entry| entry.state == state)
    }

    /// Counts by derived state, in the order `work next` lists them,
    /// formatted with cf-ui signs and words for `style`. Uses `, ` rather than
    /// `·` so the `inactive` sign (`·`) never collides with a separator.
    #[must_use]
    pub fn counts_line_styled(&self, style: crate::terminal::Style) -> crate::terminal::Line {
        let mut line = crate::terminal::Line::new();
        let mut first = true;
        for state in [
            State::Ready,
            State::Active,
            State::Landed,
            State::Waiting,
            State::Blocked,
            State::Invalid,
        ] {
            // `landed` is shown only when a task is in it, so a repository with
            // no finished-but-open task reads as it always did.
            if state == State::Landed && self.in_state(state).next().is_none() {
                continue;
            }
            if !first {
                line.text(", ");
            }
            first = false;
            let count = self.in_state(state).count();
            line.token(&state.token_for_count(count, style));
            line.text(&format!(" {count}"));
        }
        line
    }

    /// Counts by derived state in plain terminal form (zero escape bytes).
    #[must_use]
    pub fn counts_line(&self) -> String {
        self.counts_line_styled(crate::terminal::Style::Plain)
            .into_string()
    }

    /// One line naming the snapshot the verdicts were read from (R-41).
    /// The reference and target are ref names, which can hold any
    /// character git accepts, so they are shown escaped (TSK-388).
    #[must_use]
    pub fn snapshot_line(&self) -> String {
        use crate::git::{display_message, display_text};
        let tips = self
            .snapshots
            .iter()
            .map(
                |snapshot| match (&snapshot.reference, &snapshot.tip, &snapshot.problem) {
                    (Some(reference), Some(tip), _) => {
                        format!("{}@{}", display_text(reference), &tip[..tip.len().min(9)])
                    }
                    (_, _, Some(problem)) => format!(
                        "{} ({})",
                        display_text(&snapshot.target),
                        display_message(problem)
                    ),
                    _ => format!("{} (not found)", display_text(&snapshot.target)),
                },
            )
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "snapshot: {tips}; fetched {}",
            self.fetched_at
                .as_deref()
                .unwrap_or("never (local refs only)")
        )
    }
}

/// `name` as machine output carries it: the exact text, or the display
/// form for a name that is not valid UTF-8, which no text can hold.
fn exact_text(name: &GitName) -> String {
    name.rule_text()
        .map_or_else(|_| name.display().to_string(), str::to_owned)
}

/// The identity of a target name, for comparing a branch with declared
/// targets: `main`, `refs/heads/main`, `origin/main` and
/// `refs/remotes/origin/main` name one line; a target on another remote
/// (`refs/remotes/upstream/main`) keeps its remote.
fn canonical_target(declared: &str) -> String {
    declared
        .strip_prefix("refs/heads/")
        .or_else(|| declared.strip_prefix("refs/remotes/origin/"))
        .or_else(|| declared.strip_prefix("origin/"))
        .unwrap_or(declared)
        .to_string()
}

/// A resolved target: the ref read, its tip, or why it cannot be read.
type Resolved = Result<Option<(String, git2::Oid)>, String>;

/// Resolve a declared target exactly as `work start` does
/// ([`super::resolve_work_target_checked`]): a bare name reads the local
/// branch, or its configured upstream when the local branch is strictly
/// behind it, and `origin/<name>` only where no local branch exists; an
/// explicit ref is read as written. One resolver, so `work next`,
/// `work claim` and `work start` read one line. `Ok(None)` when the target
/// resolves nowhere here; an error when the local branch and its upstream
/// have diverged.
fn resolve_target(repo_root: &Path, repo: &Repository, declared: &str) -> Resolved {
    let resolved = super::resolve_work_target_checked(repo_root, Some(declared))
        .map_err(|error| error.to_string())?;
    let Some(resolved) = resolved else {
        return Ok(None);
    };
    Ok(super::work_start::target_reference(repo, &resolved.target)
        .map_err(|error| error.to_string())?
        .map(|commit| (resolved.target, commit.id())))
}

/// A resolved target as output shows it (`upstream/main`, not
/// `refs/remotes/upstream/main`).
fn shown(target: &str) -> String {
    target
        .strip_prefix("refs/remotes/")
        .or_else(|| target.strip_prefix("refs/heads/"))
        .unwrap_or(target)
        .to_string()
}

/// The remote `work claim` fetches before it judges `declared`: the remote
/// an explicit remote-tracking ref names; for a bare name, the configured
/// upstream remote of its local branch, or `origin` when no local branch
/// exists (a clone that reads `origin/<name>`).
///
/// # Errors
///
/// Returns the reason when an explicit remote-tracking ref names no
/// configured remote.
pub(crate) fn target_fetch_remote(
    repo: &Repository,
    declared: &str,
) -> Result<Option<String>, String> {
    // OS text rule (issue 79): a remote name that is not valid UTF-8 cannot be
    // a fetch remote CodeFlow names. The owner decides which remote is
    // refreshed, so an owner that cannot be read is an error and never a
    // quiet skip of that remote.
    let owned = |buf: git2::Buf| {
        std::str::from_utf8(&buf)
            .map(str::to_owned)
            .map_err(|_| format!("target '{declared}' names a remote that is not valid UTF-8"))
    };
    if declared.starts_with("refs/remotes/") {
        return repo
            .branch_remote_name(declared)
            .map_err(|_| format!("target '{declared}' names a remote that is not configured"))
            .and_then(owned)
            .map(Some);
    }
    if declared.starts_with("origin/") {
        return Ok(Some("origin".to_string()));
    }
    let local = format!(
        "refs/heads/{}",
        declared.strip_prefix("refs/heads/").unwrap_or(declared)
    );
    match repo.find_reference(&local) {
        Ok(_) => match repo.branch_upstream_remote(&local) {
            Ok(remote) => owned(remote).map(Some),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(error) => Err(format!(
                "cannot read upstream remote for '{declared}': {error}"
            )),
        },
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(Some("origin".to_string())),
        Err(error) => Err(format!("cannot read target branch '{declared}': {error}")),
    }
}

/// The one remote scope for fetched refs and live claim listings. Origin
/// carries published work; the target's fetch remote carries its integration
/// line. Projects may opt additional remotes into advisory claims.
///
/// `declared` is the task's target, when it declares one. A remote that
/// cannot be read is an error, never a remote left out (issue 79).
fn claim_remotes(
    repo: &Repository,
    repo_root: &Path,
    declared: Option<&str>,
) -> Result<BTreeSet<String>, String> {
    let mut remotes = BTreeSet::new();
    let has_origin = origin_available(repo.find_remote("origin"))?;
    if has_origin {
        remotes.insert("origin".to_string());
    }
    if let Some(declared) = declared {
        if let Some(remote) = target_fetch_remote(repo, declared)? {
            // A clone without origin still supports local-only claims.
            if remote != "origin" || has_origin {
                remotes.insert(remote);
            }
        }
    }
    let (policy, _) = crate::hooks::policy::Policy::load_effective(repo_root)?;
    for remote in policy.git.claim_remotes {
        if remote.starts_with('-') || !git2::Remote::is_valid_name(&remote) {
            return Err(format!("invalid remote '{remote}' in git.claim_remotes"));
        }
        // A name git cannot find as a remote would be read as a path by
        // `git ls-remote`, so only configured remotes are accepted.
        match repo.find_remote(&remote) {
            Ok(_) => {}
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                return Err(format!(
                    "git.claim_remotes names '{remote}', which is not a configured remote; add the remote with `git remote add` or remove it from git.claim_remotes"
                ));
            }
            Err(error) => {
                return Err(format!(
                    "cannot read remote '{remote}' named in git.claim_remotes: {error}"
                ))
            }
        }
        remotes.insert(remote);
    }
    Ok(remotes)
}

#[derive(Debug, Default)]
struct WorkBranches {
    /// Claims by task id: exact branch names with their tips.
    claims: BTreeMap<String, Vec<(GitName, git2::Oid)>>,
    /// Branches on remotes outside the claim scope by task id: the remote
    /// and the branch name on it.
    unrelated: BTreeMap<String, Vec<(GitName, GitName)>>,
}

impl WorkBranches {
    fn information(&self, task_id: &str, target: &str) -> Vec<String> {
        self.unrelated
            .get(task_id)
            .into_iter()
            .flatten()
            .map(|(remote, branch)| {
                let remote = remote.display();
                format!(
                    "also on {remote}: {} (not a claim: {remote} does not carry work to {})",
                    branch.display(),
                    crate::git::display_text(&shown(target))
                )
            })
            .collect()
    }
}

/// Local branches and branches on claim remotes, plus information about
/// branches on unrelated remotes. Origin's published copy shares its local
/// branch name; other claim remotes keep their remote name.
fn visible_work_branches(
    repo: &Repository,
    prefixes: &[String],
    ids: &BTreeSet<String>,
    scope: &BTreeSet<String>,
) -> Result<WorkBranches, String> {
    let mut carried = WorkBranches::default();
    let branches = repo.branches(None).map_err(|error| error.to_string())?;
    let remotes = crate::git::name::remote_names(repo).map_err(|error| error.to_string())?;
    let mut seen = BTreeSet::new();
    for branch in branches {
        let (branch, kind) = branch.map_err(|error| error.to_string())?;
        // OS text rule (issue 79, `docs/architecture.md`): the name is exact
        // bytes, matched against work prefixes and task ids by prefix. A
        // branch that is not valid UTF-8 still claims its task id, and two
        // different names are two claims.
        let name = crate::git::name::branch_name(&branch).map_err(|error| error.to_string())?;
        let (name, short, unrelated) = match kind {
            BranchType::Local => (name.clone(), name, None),
            BranchType::Remote => {
                // The owner is the longest configured remote whose name the
                // branch starts with, followed by `/`, compared as bytes.
                let Some(remote) = remotes
                    .iter()
                    .filter(|remote| name.starts_with(remote.joined(b"/").bytes()))
                    .max_by_key(|remote| remote.bytes().len())
                else {
                    continue;
                };
                let Some(short) = name
                    .strip_prefix(remote.joined(b"/").bytes())
                    .filter(|short| short.bytes() != b"HEAD")
                else {
                    continue;
                };
                let shown = if remote.bytes() == b"origin" {
                    short.clone()
                } else {
                    name
                };
                // A remote outside the claim scope is compared as bytes; a
                // name that is not valid UTF-8 is never in the scope.
                let unrelated = (!scope.iter().any(|claim| claim.as_bytes() == remote.bytes()))
                    .then(|| remote.clone());
                (shown, short, unrelated)
            }
        };
        let oid = branch
            .get()
            .peel_to_commit()
            .map_err(|error| error.to_string())?
            .id();
        let Some(suffix) = work_suffix_name(prefixes, &short) else {
            continue;
        };
        let Some(id) = carried_task_id_name(&suffix, ids) else {
            continue;
        };
        if let Some(remote) = unrelated {
            carried
                .unrelated
                .entry(id)
                .or_default()
                .push((remote, short));
        } else if seen.insert((name.clone(), oid)) {
            carried.claims.entry(id).or_default().push((name, oid));
        }
    }
    Ok(carried)
}

/// The work branches of one claim scope, scanned once: targets with the
/// same claim remotes share the scan.
fn scope_scan<'a>(
    scans: &'a mut BTreeMap<BTreeSet<String>, WorkBranches>,
    repo: &Repository,
    prefixes: &[String],
    ids: &BTreeSet<String>,
    remotes: BTreeSet<String>,
) -> Result<&'a WorkBranches, String> {
    use std::collections::btree_map::Entry as Slot;
    match scans.entry(remotes) {
        Slot::Occupied(found) => Ok(found.into_mut()),
        Slot::Vacant(slot) => {
            let scan = visible_work_branches(repo, prefixes, ids, slot.key())?;
            Ok(slot.insert(scan))
        }
    }
}

/// Whether a branch tip has landed on the target tip (R-27): it is an
/// ancestor of the target, or every commit it adds is patch-equivalent there
/// (`git cherry`, for squash and rebase landings). A tip on the target's own
/// first-parent line added nothing: that is a claim not yet started, not a
/// landing. Work lands with a merge commit, so a landed tip is off that line.
/// Anything unproven is not landed.
pub(super) fn landed(
    repo: &Repository,
    repo_root: &Path,
    tip: git2::Oid,
    target: git2::Oid,
) -> bool {
    landed_within(repo, repo_root, tip, target, None)
}

/// `reachable`, when given, holds the changed-path digests of the target's
/// whole history, shared by branches judged against that target tip.
pub(super) fn landed_within(
    repo: &Repository,
    repo_root: &Path,
    tip: git2::Oid,
    target: git2::Oid,
    reachable: Option<&Reachable>,
) -> bool {
    if tip == target || history::descendant_of(repo, target, tip).unwrap_or(false) {
        return on_first_parent_line(repo, target, tip) == Some(false);
    }
    let reachable = reachable.and_then(|cell| {
        cell.get_or_init(|| reachable_digests(repo, target))
            .as_ref()
    });
    let (target_name, tip_name) = (target.to_string(), tip.to_string());
    match could_be_patch_equivalent_within(repo, target, tip, reachable) {
        Some(false) => false,
        Some(true) => cherry_all_equivalent(repo_root, &target_name, &tip_name),
        None => spawned_cherry_landed(repo_root, &target_name, &tip_name),
    }
}

/// The changed-path digests of every non-merge commit reachable from one
/// target tip, read at most once and only when a branch off the target
/// needs them. `None` inside when the history cannot be read to the end.
pub(super) type Reachable = std::cell::OnceCell<Option<std::collections::HashSet<u64>>>;

/// The changed-path digest of every non-merge commit reachable from
/// `target`: a superset of the digests any range `target ^tip` holds.
/// `None` when the walk cannot be completed.
fn reachable_digests(
    repo: &Repository,
    target: git2::Oid,
) -> Option<std::collections::HashSet<u64>> {
    let mut digests = std::collections::HashSet::new();
    let mut walk = history::revwalk(repo).ok()?;
    walk.push(target).ok()?;
    for oid in walk {
        let commit = repo.find_commit(oid.ok()?).ok()?;
        if history::parents(repo, &commit).ok()?.len() <= 1 {
            if let Some(paths) = changed_paths(repo, &commit) {
                digests.insert(paths);
            }
        }
    }
    Some(digests)
}

/// Whether every commit `tip` adds over `target` is patch-equivalent there.
/// `git cherry` skips merge commits, so a range holding a merge (whose
/// resolution may carry its own change) is never proven this way.
pub(crate) fn cherry_landed(repo_root: &Path, target: &str, tip: &str) -> bool {
    if target.starts_with('-') || tip.starts_with('-') {
        return false;
    }
    let resolved = Repository::open(repo_root).ok().and_then(|repo| {
        let oid = |name: &str| {
            repo.revparse_single(name)
                .ok()?
                .peel_to_commit()
                .ok()
                .map(|c| c.id())
        };
        Some((oid(target)?, oid(tip)?, repo))
    });
    match resolved {
        Some((target, tip, repo)) => cherry_landed_in(&repo, repo_root, target, tip),
        None => spawned_cherry_landed(repo_root, target, tip),
    }
}

/// [`cherry_landed`] on resolved commits. Only `git cherry` proves a
/// landing; an in-process read first rules out the ranges it could never
/// prove, so thousands of stale branches cost no process each (R-103).
fn cherry_landed_in(
    repo: &Repository,
    repo_root: &Path,
    target: git2::Oid,
    tip: git2::Oid,
) -> bool {
    let (target_name, tip_name) = (target.to_string(), tip.to_string());
    match could_be_patch_equivalent(repo, target, tip) {
        Some(false) => false,
        Some(true) => cherry_all_equivalent(repo_root, &target_name, &tip_name),
        None => spawned_cherry_landed(repo_root, &target_name, &tip_name),
    }
}

pub(super) fn spawned_cherry_landed(repo_root: &Path, target: &str, tip: &str) -> bool {
    if history::check_command(repo_root).is_err() {
        return false;
    }
    let range = format!("{target}..{tip}");
    let merges = git(
        repo_root,
        &["rev-list", "--merges", "--max-count=1", &range],
    );
    if !merges.is_ok_and(|out| out.is_empty()) {
        return false;
    }
    cherry_all_equivalent(repo_root, target, tip)
}

pub(super) fn cherry_all_equivalent(repo_root: &Path, target: &str, tip: &str) -> bool {
    if history::check_command(repo_root).is_err() {
        return false;
    }
    git(repo_root, &["cherry", target, tip])
        .is_ok_and(|out| !out.is_empty() && out.split('\n').all(|line| line.starts_with("- ")))
}

/// Whether `git cherry target tip` could find every commit of `tip`
/// patch-equivalent on `target`, from what each commit changes: a patch id
/// hashes the name of every changed path with its whitespace removed, so
/// equal patch ids need equal changed paths under that same normalisation,
/// and a `tip` commit whose paths no `target` commit changes can never be
/// matched. `Some(false)` also covers a merge in
/// the range and a range that adds nothing, where the spawned check says
/// the same. `None` when the commits cannot be read here, or a commit changes
/// nothing: the spawned check then decides alone.
fn could_be_patch_equivalent(repo: &Repository, target: git2::Oid, tip: git2::Oid) -> Option<bool> {
    could_be_patch_equivalent_within(repo, target, tip, None)
}

#[cfg(test)]
thread_local! {
    /// Test only: how many walks of `target ^tip` this thread has made.
    static UPSTREAM_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`could_be_patch_equivalent`], first checked against `reachable`, the
/// digests of the target's whole history (see [`reachable_digests`]). A
/// commit whose digest is not there is in no range of the target either,
/// so the walk of `target ^tip`, which on a long history costs one guarded
/// step per commit for every branch, is made only when each digest is
/// there. The answer is the same with or without `reachable`.
fn could_be_patch_equivalent_within(
    repo: &Repository,
    target: git2::Oid,
    tip: git2::Oid,
    reachable: Option<&std::collections::HashSet<u64>>,
) -> Option<bool> {
    let mut added = Vec::new();
    let mut walk = history::revwalk(repo).ok()?;
    walk.push(tip).ok()?;
    walk.hide(target).ok()?;
    for oid in walk {
        let commit = repo.find_commit(oid.ok()?).ok()?;
        if history::parents(repo, &commit).ok()?.len() > 1 {
            return Some(false);
        }
        added.push(changed_paths(repo, &commit)?);
    }
    if added.is_empty() {
        return Some(false);
    }
    if let Some(reachable) = reachable {
        if !added.iter().all(|paths| reachable.contains(paths)) {
            return Some(false);
        }
    }
    #[cfg(test)]
    UPSTREAM_WALKS.with(|walks| walks.set(walks.get() + 1));
    let mut upstream = std::collections::HashSet::new();
    let mut walk = history::revwalk(repo).ok()?;
    walk.push(target).ok()?;
    walk.hide(tip).ok()?;
    for oid in walk {
        let commit = repo.find_commit(oid.ok()?).ok()?;
        // `git cherry` compares against non-merge commits only.
        if history::parents(repo, &commit).ok()?.len() <= 1 {
            if let Some(paths) = changed_paths(repo, &commit) {
                upstream.insert(paths);
            }
        }
    }
    Some(added.iter().all(|paths| upstream.contains(paths)))
}

thread_local! {
    /// Changed-path digests by commit id. A commit id names its content, so
    /// the memo holds across repositories; it is cleared when large.
    static CHANGED_PATHS: std::cell::RefCell<std::collections::HashMap<git2::Oid, Option<u64>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// A digest of the paths `commit` changes against its first parent (the
/// diff `git cherry` takes a patch id of), each normalised as the patch id
/// normalises it: every whitespace byte removed, so `a b` and `ab` are one
/// path, as they are to `git cherry` after a rename. Both names of a changed
/// pair count, as both enter the patch id. `None` when the commit changes
/// nothing or cannot be read.
fn changed_paths(repo: &Repository, commit: &git2::Commit<'_>) -> Option<u64> {
    history::parents(repo, commit).ok()?;
    if let Some(known) = CHANGED_PATHS.with(|memo| memo.borrow().get(&commit.id()).copied()) {
        return known;
    }
    let digest = (|| {
        let tree = commit.tree().ok()?;
        let parent = match history::parents(repo, commit).ok()?.len() {
            0 => None,
            _ => Some(history::parent(repo, commit, 0).ok()?.tree().ok()?),
        };
        let diff = repo
            .diff_tree_to_tree(parent.as_ref(), Some(&tree), None)
            .ok()?;
        paths_digest(
            diff.deltas()
                .flat_map(|delta| [delta.old_file().path_bytes(), delta.new_file().path_bytes()])
                .flatten()
                .map(patch_id_path)
                .collect(),
        )
    })();
    CHANGED_PATHS.with(|memo| {
        let mut memo = memo.borrow_mut();
        if memo.len() > 200_000 {
            memo.clear();
        }
        memo.insert(commit.id(), digest);
    });
    digest
}

/// One digest of the paths a commit changes, each as [`patch_id_path`] gives
/// it; `None` when there are none.
pub(super) fn paths_digest(mut paths: Vec<Vec<u8>>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    if paths.is_empty() {
        return None;
    }
    paths.sort_unstable();
    paths.dedup();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    paths.hash(&mut hasher);
    Some(hasher.finish())
}

/// A path as a patch id hashes it: without the bytes C's `isspace` matches
/// (git's `remove_space`).
pub(super) fn patch_id_path(path: &[u8]) -> Vec<u8> {
    path.iter()
        .copied()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        .collect()
}

/// Whether `tip` is on the first-parent line of `target`, by parent links
/// alone (commit dates need not follow ancestry). `None` when the walk
/// cannot be completed, which proves nothing.
fn on_first_parent_line(repo: &Repository, target: git2::Oid, tip: git2::Oid) -> Option<bool> {
    let _judgment = history::judgment();
    let mut current = repo.find_commit(target).ok()?;
    loop {
        if current.id() == tip {
            return Some(true);
        }
        if history::parents(repo, &current).ok()?.is_empty() {
            return Some(false);
        }
        current = history::parent(repo, &current, 0).ok()?;
    }
}

/// Split the branches carrying one task into open claims and landed
/// branches, by name (a local branch and its `origin/` copy are one name,
/// open when any of its tips has not landed).
fn split_landed(
    branches: &[(GitName, git2::Oid)],
    mut landed: impl FnMut(git2::Oid) -> bool,
) -> (Vec<GitName>, Vec<GitName>) {
    let mut open = BTreeSet::new();
    let mut done = BTreeSet::new();
    for (name, tip) in branches {
        if landed(*tip) {
            done.insert(name.clone());
        } else {
            open.insert(name.clone());
        }
    }
    let done = done.difference(&open).cloned().collect();
    (open.into_iter().collect(), done)
}

/// The most commits walked from a landed tip to the line it left.
const LANDED_WALK_LIMIT: usize = 100_000;

/// The first-parent line of one target tip, read at most once and only when
/// a landed branch needs it.
type LandLine = std::cell::OnceCell<Option<std::collections::HashSet<git2::Oid>>>;

/// The landed branches among `done` whose work reached `target` beyond the
/// task's own record (TSK-1038). A branch whose commits only filed or
/// amended `task_id`'s record is not finished work, so the task stays
/// startable. A branch whose commits cannot be read to the end proves
/// nothing, the same rule [`landed`] follows, so it does not count.
fn landed_work_branches(
    repo: &Repository,
    line: &LandLine,
    claims: &[(GitName, git2::Oid)],
    done: &[GitName],
    target: git2::Oid,
    task_id: &str,
) -> Vec<GitName> {
    if done.is_empty() {
        return Vec::new();
    }
    let _judgment = history::judgment();
    let Some(line) = line.get_or_init(|| first_parent_line(repo, target)) else {
        return Vec::new();
    };
    done.iter()
        .filter(|name| {
            claims.iter().any(|(seen, tip)| {
                seen == *name && adds_work_beyond_record(repo, line, *tip, task_id)
            })
        })
        .cloned()
        .collect()
}

/// The commits on the first-parent line of `target`, by parent links alone.
/// `None` when the walk cannot be completed.
pub(super) fn first_parent_line(
    repo: &Repository,
    target: git2::Oid,
) -> Option<std::collections::HashSet<git2::Oid>> {
    let mut line = std::collections::HashSet::new();
    let mut current = repo.find_commit(target).ok()?;
    loop {
        line.insert(current.id());
        if history::parents(repo, &current).ok()?.is_empty() {
            return Some(line);
        }
        current = history::parent(repo, &current, 0).ok()?;
    }
}

/// Whether `commit`, against its first parent, changes no path other than
/// `task_id`'s own task record.
fn changes_only_record(
    repo: &Repository,
    commit: &git2::Commit<'_>,
    task_id: &str,
) -> Result<bool, git2::Error> {
    let own_record = format!("{task_id}.md");
    let is_own_record = |bytes: &[u8]| {
        std::str::from_utf8(bytes).is_ok_and(|path| {
            record_kind_for_tree_path(path) == Some(RecordKind::Task)
                && path.rsplit('/').next() == Some(own_record.as_str())
        })
    };
    let parent_tree = if history::parents(repo, commit)?.is_empty() {
        None
    } else {
        Some(history::parent(repo, commit, 0)?.tree()?)
    };
    let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&commit.tree()?), None)?;
    let only = diff.deltas().all(|delta| {
        [delta.old_file().path_bytes(), delta.new_file().path_bytes()]
            .into_iter()
            .flatten()
            .all(is_own_record)
    });
    Ok(only)
}

/// Whether a landed `tip` changed any path other than `task_id`'s own task
/// record. The branch's own commits are the first-parent chain from `tip`
/// down to the commit where it left the target's first-parent `line`; a
/// merge commit on that chain (the line merged in) is skipped, since its
/// diff against its first parent is the line's work, not the branch's.
fn adds_work_beyond_record(
    repo: &Repository,
    line: &std::collections::HashSet<git2::Oid>,
    tip: git2::Oid,
    task_id: &str,
) -> bool {
    let Ok(mut current) = repo.find_commit(tip) else {
        return false;
    };
    for _ in 0..LANDED_WALK_LIMIT {
        if line.contains(&current.id()) {
            return false;
        }
        let Ok(parents) = history::parents(repo, &current) else {
            return false;
        };
        if parents.len() < 2 {
            match changes_only_record(repo, &current, task_id) {
                Ok(true) => {}
                Ok(false) => return true,
                Err(_) => return false,
            }
        }
        // The chain ends at a root that never met the line: unproven.
        let Some(&first) = parents.first() else {
            return false;
        };
        match repo.find_commit(first) {
            Ok(parent) => current = parent,
            Err(_) => return false,
        }
    }
    false
}

/// The suggested command for a task whose work has landed while its record
/// is open (TSK-1038): the one command that settles the record.
#[must_use]
pub fn landed_status_command(task_id: &str) -> String {
    format!("codeflow task status {task_id} complete")
}

fn landed_reason(status: &str) -> String {
    format!("its work has landed on its target but the record is still {status}")
}

fn fetched_at(repo: &Repository) -> Option<String> {
    let modified = std::fs::metadata(repo.commondir().join("FETCH_HEAD"))
        .and_then(|meta| meta.modified())
        .ok()?;
    Some(super::rfc3339_at(modified))
}

/// A record's path as a message shows it: `/` between the parts on every
/// platform, and each byte that is not UTF-8 escaped (`\xff`). The separator
/// is changed first, so the backslash of an escape is kept.
fn shown_record_path(relative: &Path) -> String {
    let bytes = relative
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .map(|byte| match *byte {
            b'\\' if cfg!(windows) => b'/',
            byte => byte,
        })
        .collect();
    GitName::from_vec(bytes).display().to_string()
}

/// The declared targets of the task records in the working tree, as
/// written, and the default target for records that declare none. A record
/// that cannot be read is left out and named in `skipped`.
fn declared_targets(
    repo_root: &Path,
    skipped: &mut Vec<SkippedRecord>,
) -> Result<BTreeSet<String>, String> {
    let mut ids = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for path in crate::workgraph::layout::task_record_files(&repo_root.join("project-management"))
        .map_err(|error| error.to_string())?
    {
        let shown = || shown_record_path(path.strip_prefix(repo_root).unwrap_or(&path));
        // A record whose name is not UTF-8 may still declare a target, so it
        // is named as skipped, never left out without a word.
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            skipped.push(SkippedRecord {
                path: shown(),
                at: "working tree".to_string(),
                reason: NAME_NOT_UTF8.to_string(),
                may_hide_target: true,
            });
            continue;
        };
        if ids.insert(stem.to_string()) {
            match super::work_start::declared_work_target_at(&path) {
                Ok(Some(target)) => {
                    targets.insert(target);
                }
                Ok(None) => {}
                Err(error) => skipped.push(SkippedRecord {
                    path: shown(),
                    at: "working tree".to_string(),
                    reason: match error {
                        WorkStartError::InvalidGraph(reason) => reason,
                        other => other.to_string(),
                    },
                    may_hide_target: true,
                }),
            }
        }
    }
    if let Some(default) =
        super::default_work_target(repo_root).map_err(|error| error.to_string())?
    {
        targets.insert(default);
    }
    Ok(targets)
}

/// Declared targets resolved once each, as `work start` resolves them.
struct Targets<'a> {
    repo_root: &'a Path,
    repo: &'a Repository,
    seen: BTreeMap<String, Resolved>,
}

impl<'a> Targets<'a> {
    fn new(repo_root: &'a Path, repo: &'a Repository) -> Self {
        Self {
            repo_root,
            repo,
            seen: BTreeMap::new(),
        }
    }

    fn resolve(&mut self, declared: &str) -> Resolved {
        self.seen
            .entry(declared.to_string())
            .or_insert_with(|| resolve_target(self.repo_root, self.repo, declared))
            .clone()
    }
}

/// One target tip read: the declared target, the resolved ref, its tip and
/// the records there, shared with every other tip on the same tree.
type Tip = (String, String, git2::Oid, Rc<BTreeMap<String, Record>>);

/// Read each declared target's tip once (two spellings of one ref are one
/// tip) and name every snapshot, including the ones that cannot be read.
/// Each distinct tree is parsed once (R-103): refs on one tree keep their
/// own identity and are judged apart, over one shared set of records.
fn read_tips(
    repo: &Repository,
    targets: &mut Targets<'_>,
    declared: BTreeSet<String>,
    snapshots: &mut Vec<Snapshot>,
    skipped: &mut Vec<SkippedRecord>,
) -> Result<Vec<Tip>, String> {
    let mut tips: Vec<Tip> = Vec::new();
    let mut parsed: BTreeMap<git2::Oid, Rc<BTreeMap<String, Record>>> = BTreeMap::new();
    for target in declared {
        let (reference, tip, problem) = match targets.resolve(&target) {
            Ok(Some((reference, oid))) => (Some(reference), Some(oid), None),
            Ok(None) => (None, None, None),
            Err(problem) => (None, None, Some(problem)),
        };
        if let (Some(reference), Some(oid)) = (&reference, tip) {
            if tips
                .iter()
                .any(|(_, seen, tip, _)| seen == reference && *tip == oid)
            {
                continue;
            }
            let tree = repo
                .find_commit(oid)
                .and_then(|commit| commit.tree())
                .map_err(|error| error.to_string())?;
            let records = if let Some(records) = parsed.get(&tree.id()) {
                Rc::clone(records)
            } else {
                // Kept for the call, so a dependency on this line later
                // reads these records instead of walking the tree again. A
                // record that cannot be read is left out and named; the rest
                // is listed (TSK-1838).
                let (records, left_out) =
                    super::work_start::kept_tree_records_skipping(repo, &tree)
                        .map_err(|error| error.to_string())?;
                skipped.extend(left_out.into_iter().map(|(path, reason)| SkippedRecord {
                    path,
                    at: shown(reference),
                    reason,
                    may_hide_target: false,
                }));
                parsed.insert(tree.id(), Rc::clone(&records));
                records
            };
            tips.push((target.clone(), reference.clone(), oid, records));
        }
        snapshots.push(Snapshot {
            target,
            reference: reference.as_deref().map(shown),
            tip: tip.map(|oid| oid.to_string()),
            problem,
        });
    }
    Ok(tips)
}

/// The unmet needs of one open task, judged edge by edge with the readiness
/// core before the task can contribute to any waiting count.
enum TaskNeeds {
    /// Every dependency was judged and none was structurally invalid; holds the
    /// deduplicated predecessor ids whose edges are currently unmet.
    Unmet(Vec<String>),
    /// The task itself is invalid or at least one of its dependencies fails
    /// with an invalid-record error (regardless of `depends_on` order); holds
    /// that error.
    Invalid(String),
}

/// Judge every dependency of `record` on `reference` with the same per-edge
/// readiness check `validate_anchored_task` uses. Already-satisfied edges
/// (including completed predecessors on this target or met research/decision
/// pins) are excluded, and any invalid dependency marks the whole task invalid
/// for counting so `depends_on` order never changes the result.
fn eval_unmet_needs(
    repo: &Repository,
    records: &BTreeMap<String, Record>,
    record: &Record,
    reference: &str,
) -> (TaskNeeds, Vec<String>) {
    let mut unmet = Vec::new();
    let mut outside = Vec::new();
    for dep in &record.depends_on {
        match super::work_start::check_dependency(repo, records, &record.id, reference, dep) {
            Ok(()) => {}
            Err(error) => match error.not_ready() {
                // A research or decision pin that fails is no need between
                // tasks: finishing the named task does not meet it, so it
                // gives that task no count, no place and no mark. It is a
                // wait of its own, with its reason.
                NotReady::Waiting if dep.kind != DependencyKind::Code => {
                    outside.push(error.to_string());
                }
                NotReady::Waiting => {
                    // A predecessor finished on another line, or on a line
                    // not fetched here, waits on that line, not on a task:
                    // the report names that edge's own error.
                    if matches!(
                        error,
                        WorkStartError::DependencyOnOtherLine { .. }
                            | WorkStartError::DependencyLineUnknown { .. }
                    ) {
                        outside.push(error.to_string());
                    }
                    if !unmet.contains(&dep.id) {
                        unmet.push(dep.id.clone());
                    }
                }
                NotReady::Invalid => {
                    let reason = error.to_string();
                    return (TaskNeeds::Invalid(reason.clone()), vec![reason]);
                }
                NotReady::Closed | NotReady::Blocked => {}
            },
        }
    }
    (TaskNeeds::Unmet(unmet), outside)
}

/// Nodes inside a compact contributing subgraph (`0..rev_adj.len()`) that
/// belong to a dependency cycle (an SCC of two or more nodes, or a self-edge),
/// computed iteratively. Returns `(in_cycle, steps)`.
fn cycle_members(rev_adj: &[Vec<usize>], self_loop: &[bool]) -> (Vec<bool>, usize) {
    let m = rev_adj.len();
    let mut in_cycle = self_loop.to_vec();
    let mut index_of = vec![usize::MAX; m];
    let mut lowlink = vec![0usize; m];
    let mut on_stack = vec![false; m];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    let mut next_index = 0usize;
    let mut steps = 0usize;

    for start in 0..m {
        if index_of[start] != usize::MAX {
            continue;
        }
        index_of[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));
        steps += 1;

        while let Some((v, next_edge)) = call_stack.last_mut() {
            let v = *v;
            if *next_edge < rev_adj[v].len() {
                let w = rev_adj[v][*next_edge];
                *next_edge += 1;
                steps += 1;
                if w == v {
                    in_cycle[v] = true;
                    continue;
                }
                if index_of[w] == usize::MAX {
                    index_of[w] = next_index;
                    lowlink[w] = next_index;
                    next_index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(index_of[w]);
                }
            } else {
                call_stack.pop();
                if let Some((parent, _)) = call_stack.last() {
                    let parent = *parent;
                    lowlink[parent] = lowlink[parent].min(lowlink[v]);
                }
                if lowlink[v] == index_of[v] {
                    let mut component = Vec::new();
                    while let Some(member) = tarjan_stack.pop() {
                        on_stack[member] = false;
                        component.push(member);
                        if member == v {
                            break;
                        }
                    }
                    if component.len() > 1 {
                        for member in component {
                            in_cycle[member] = true;
                        }
                    }
                }
            }
        }
    }
    (in_cycle, steps)
}

/// Compact reverse-edge subgraph reachable from `ready_with_waiters`: local id
/// mapping, deduplicated reverse adjacency, self-loop flags, and walk steps.
struct ContributingSubgraph {
    local_id: std::collections::HashMap<usize, usize>,
    rev_adj: Vec<Vec<usize>>,
    self_loop: Vec<bool>,
    steps: usize,
}

/// Discover only the subgraph reachable from Ready tasks with waiters. Because
/// reversing all edges preserves SCCs, every cycle touching any node in this
/// subgraph lies completely inside it.
fn contributing_subgraph(
    ready_with_waiters: &[usize],
    waiters: &std::collections::HashMap<usize, Vec<usize>>,
    self_loops: &std::collections::HashSet<usize>,
) -> ContributingSubgraph {
    let mut steps = 0usize;
    let mut local_id: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut rev_adj: Vec<Vec<usize>> = Vec::new();
    let mut self_loop: Vec<bool> = Vec::new();
    let mut queue = std::collections::VecDeque::new();

    for &r in ready_with_waiters {
        if let std::collections::hash_map::Entry::Vacant(slot) = local_id.entry(r) {
            slot.insert(rev_adj.len());
            rev_adj.push(Vec::new());
            self_loop.push(self_loops.contains(&r));
            queue.push_back(r);
        }
    }
    while let Some(global) = queue.pop_front() {
        let from_local = local_id[&global];
        steps += 1;
        if let Some(next_list) = waiters.get(&global) {
            let mut edges = Vec::with_capacity(next_list.len());
            for &next_global in next_list {
                steps += 1;
                let to_local = if let Some(&existing) = local_id.get(&next_global) {
                    existing
                } else {
                    let id = rev_adj.len();
                    local_id.insert(next_global, id);
                    rev_adj.push(Vec::new());
                    self_loop.push(self_loops.contains(&next_global));
                    queue.push_back(next_global);
                    id
                };
                edges.push(to_local);
            }
            edges.sort_unstable();
            edges.dedup();
            rev_adj[from_local] = edges;
        }
    }
    ContributingSubgraph {
        local_id,
        rev_adj,
        self_loop,
        steps,
    }
}

/// The waiter edges among valid open tasks: one pass over the entries and
/// their unmet needs, no matrix.
struct NeedGraph {
    /// Task id to entry index, for valid (judged, not invalid) entries; the
    /// first entry wins when several tips list the same task.
    index: std::collections::HashMap<String, usize>,
    /// Entry index to the entries that need it directly.
    waiters: std::collections::HashMap<usize, Vec<usize>>,
    self_loops: std::collections::HashSet<usize>,
}

impl NeedGraph {
    fn new(entries: &[Entry], needs: &[TaskNeeds]) -> Self {
        let mut index = std::collections::HashMap::new();
        for (position, (entry, need)) in entries.iter().zip(needs).enumerate() {
            if entry.state != State::Invalid && !matches!(need, TaskNeeds::Invalid(_)) {
                index.entry(entry.task_id.clone()).or_insert(position);
            }
        }
        let mut waiters: std::collections::HashMap<usize, Vec<usize>> =
            std::collections::HashMap::new();
        let mut self_loops = std::collections::HashSet::new();
        for (u, (entry, need)) in entries.iter().zip(needs).enumerate() {
            if entry.state == State::Invalid {
                continue;
            }
            let TaskNeeds::Unmet(dep_ids) = need else {
                continue;
            };
            for dep_id in dep_ids {
                if let Some(&v) = index.get(dep_id.as_str()) {
                    if v == u {
                        self_loops.insert(u);
                    } else {
                        waiters.entry(v).or_default().push(u);
                    }
                }
            }
        }
        Self {
            index,
            waiters,
            self_loops,
        }
    }
}

/// Fill [`Entry::waiting_tasks`] for every `State::Ready` entry by walking only
/// the subgraph reachable from Ready tasks that have at least one direct
/// waiter. Uses no matrix over all tasks, pays zero graph steps for tasks
/// without needs or outside the Ready-reachable subgraph, and returns the
/// number of graph-walk steps taken.
#[cfg(test)]
fn apply_waiting_counts(entries: &mut [Entry], needs: &[TaskNeeds]) -> usize {
    let graph = NeedGraph::new(entries, needs);
    waiting_counts(entries, &graph).0
}

/// The waiting counts over a built [`NeedGraph`]; also returns the
/// entries of the counted part, where a place can be lifted.
fn waiting_counts(entries: &mut [Entry], graph: &NeedGraph) -> (usize, Vec<usize>) {
    for entry in entries.iter_mut() {
        entry.waiting_tasks = (entry.state == State::Ready).then_some(0);
    }
    let ready_with_waiters: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(index, entry)| entry.state == State::Ready && graph.waiters.contains_key(index))
        .map(|(index, _)| index)
        .collect();
    if ready_with_waiters.is_empty() {
        return (0, Vec::new());
    }

    let subgraph = contributing_subgraph(&ready_with_waiters, &graph.waiters, &graph.self_loops);
    let (in_cycle, scc_steps) = cycle_members(&subgraph.rev_adj, &subgraph.self_loop);
    let mut steps = subgraph.steps + scc_steps;
    let mut reached: Vec<usize> = subgraph.local_id.keys().copied().collect();
    reached.sort_unstable();

    // Count distinct non-cyclic open waiters per Ready root with a flat stamp
    // vector over the contributing subgraph only (no matrix).
    let mut seen = vec![0u32; subgraph.rev_adj.len()];
    let mut stamp = 0u32;
    let mut stack = Vec::new();
    for &r in &ready_with_waiters {
        let r_local = subgraph.local_id[&r];
        stamp = stamp.wrapping_add(1);
        seen[r_local] = stamp;
        stack.push(r_local);
        let mut count = 0usize;
        while let Some(x) = stack.pop() {
            steps += 1;
            for &y in &subgraph.rev_adj[x] {
                steps += 1;
                if in_cycle[y] || seen[y] == stamp {
                    continue;
                }
                seen[y] = stamp;
                count += 1;
                stack.push(y);
            }
        }
        entries[r].waiting_tasks = Some(count);
    }
    (steps, reached)
}

/// The facts of one open task the order reads besides its needs.
struct OrderInput {
    /// What the task waits on outside the records' task graph, one reason
    /// per wait; empty when it waits on open tasks only.
    outside: Vec<String>,
    /// The task's `first` mark as parsed, when it has one.
    mark: Option<Result<FirstMark, String>>,
}

/// The order inside the repository (TSK-1838) for every Ready entry: the
/// winning `first` mark and the ready tasks it needs, then the feature's
/// place (lifted by earlier features that wait on the task), then waiting
/// work, then the id. Fills [`Entry::order`] and returns the winning mark,
/// the ignored marks and the graph-walk steps taken. Walks only from the
/// marked tasks and from Ready tasks with waiters, and only when a place or a
/// mark exists.
fn apply_order(
    entries: &mut [Entry],
    needs: &[TaskNeeds],
    inputs: &[OrderInput],
    graph: &NeedGraph,
    reached: &[usize],
) -> (Option<MarkReport>, Vec<IgnoredMark>, usize) {
    let has_place = entries.iter().any(|entry| entry.order.place.is_some());
    let has_mark = inputs.iter().any(|input| input.mark.is_some());
    if !has_place && !has_mark {
        return (None, Vec::new(), 0);
    }
    let marked: Vec<usize> = inputs
        .iter()
        .enumerate()
        .filter(|(_, input)| matches!(input.mark, Some(Ok(_))))
        .map(|(u, _)| u)
        .collect();
    // Circles among the work a lift or a mark reaches and what that work
    // needs: a circle that frees no ready task lies outside the counted part.
    let mut starts = marked.clone();
    if has_place {
        starts.extend_from_slice(reached);
    }
    let (circles, mut steps) = circles_reached(&starts, needs, graph);
    if has_place {
        steps += lift_places(entries, needs, inputs, graph, &circles);
    }
    if !has_mark {
        return (None, Vec::new(), steps);
    }
    let (report, ignored, walked) = choose_and_carry_mark(entries, needs, inputs, graph, &circles);
    (report, ignored, steps + walked)
}

/// The entries in a dependency circle among those reachable from `starts`
/// through unmet needs, and the steps taken. Walks only that part.
fn circles_reached(
    starts: &[usize],
    needs: &[TaskNeeds],
    graph: &NeedGraph,
) -> (std::collections::HashSet<usize>, usize) {
    let mut steps = 0usize;
    let mut local_id: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut globals: Vec<usize> = Vec::new();
    let mut adj: Vec<Vec<usize>> = Vec::new();
    let mut self_loop: Vec<bool> = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    for &start in starts {
        if let std::collections::hash_map::Entry::Vacant(slot) = local_id.entry(start) {
            slot.insert(globals.len());
            globals.push(start);
            adj.push(Vec::new());
            self_loop.push(false);
            queue.push_back(start);
        }
    }
    while let Some(x) = queue.pop_front() {
        steps += 1;
        let from = local_id[&x];
        let TaskNeeds::Unmet(ids) = &needs[x] else {
            continue;
        };
        let mut edges = Vec::new();
        for id in ids {
            steps += 1;
            let Some(&v) = graph.index.get(id) else {
                continue;
            };
            if v == x {
                self_loop[from] = true;
                continue;
            }
            let to = if let Some(&known) = local_id.get(&v) {
                known
            } else {
                let fresh = globals.len();
                local_id.insert(v, fresh);
                globals.push(v);
                adj.push(Vec::new());
                self_loop.push(false);
                queue.push_back(v);
                fresh
            };
            edges.push(to);
        }
        adj[from] = edges;
    }
    let (in_cycle, scc_steps) = cycle_members(&adj, &self_loop);
    let circles = globals
        .iter()
        .zip(&in_cycle)
        .filter(|(_, &cyclic)| cyclic)
        .map(|(&global, _)| global)
        .collect();
    (circles, steps + scc_steps)
}

/// One step of the [`Stuck`] walk at one task.
enum Step {
    /// Every need is known to move: the task moves.
    Moves,
    /// A need cannot move: neither can the task.
    Stuck,
    /// A need below is not known yet: decide it first.
    Below(usize),
}

/// Which open tasks cannot move, learned once per task for one call: a task
/// cannot move when it has a record error, waits on something outside the
/// records' task graph, stands in a circle, needs a task that is not open
/// here, or needs, directly or through others, a task that cannot move.
#[derive(Default)]
struct Stuck {
    known: std::collections::HashMap<usize, bool>,
}

impl Stuck {
    /// Whether entry `start` cannot move, and the steps taken to learn it.
    /// Walks only the needs below `start` that are not known yet.
    fn of(
        &mut self,
        start: usize,
        entries: &[Entry],
        needs: &[TaskNeeds],
        inputs: &[OrderInput],
        graph: &NeedGraph,
        circles: &std::collections::HashSet<usize>,
    ) -> (bool, usize) {
        if let Some(&known) = self.known.get(&start) {
            return (known, 0);
        }
        let own = |u: usize| {
            entries[u].state == State::Invalid
                || !inputs[u].outside.is_empty()
                || circles.contains(&u)
                || matches!(needs[u], TaskNeeds::Invalid(_))
        };
        let mut steps = 0usize;
        // Depth first, each task decided after the needs below it.
        let mut open = std::collections::HashSet::new();
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        open.insert(start);
        while let Some(&(x, from)) = stack.last() {
            steps += 1;
            let ids: &[String] = match &needs[x] {
                TaskNeeds::Unmet(ids) if !own(x) => ids,
                _ => &[],
            };
            let mut step = if own(x) { Step::Stuck } else { Step::Moves };
            let mut at = from;
            while matches!(step, Step::Moves) && at < ids.len() {
                steps += 1;
                match graph.index.get(&ids[at]) {
                    None => step = Step::Stuck,
                    Some(&v) if v == x => {}
                    Some(&v) => match self.known.get(&v) {
                        Some(true) => step = Step::Stuck,
                        Some(false) => {}
                        // A need already on the walk is a circle the circle
                        // search did not reach: it cannot move.
                        None if open.contains(&v) => step = Step::Stuck,
                        None => step = Step::Below(v),
                    },
                }
                if matches!(step, Step::Moves) {
                    at += 1;
                }
            }
            match step {
                Step::Below(v) => {
                    // Come back to this same need once it is known.
                    if let Some(top) = stack.last_mut() {
                        top.1 = at;
                    }
                    open.insert(v);
                    stack.push((v, 0));
                }
                Step::Moves | Step::Stuck => {
                    self.known.insert(x, matches!(step, Step::Stuck));
                    open.remove(&x);
                    stack.pop();
                }
            }
        }
        (self.known.get(&start).copied().unwrap_or(true), steps)
    }
}

/// For each Ready task with waiters, the earliest place among the open tasks
/// that wait on it, directly or through others, when each of them can really
/// move once the ready task is done ([`Stuck`]); set when earlier than its
/// own. On equal places the earlier id in the repository's id order lends.
fn lift_places(
    entries: &mut [Entry],
    needs: &[TaskNeeds],
    inputs: &[OrderInput],
    graph: &NeedGraph,
    cyclic: &std::collections::HashSet<usize>,
) -> usize {
    // A waiting task lends its place only when it can really move once the
    // ready task is done: no need of it leads, directly or through others,
    // to a circle, an outside hold, a record error or a task that is not
    // open here.
    let mut cannot_move = Stuck::default();
    let mut steps = 0usize;
    let mut lifts = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut stack = Vec::new();
    for (r, entry) in entries.iter().enumerate() {
        if entry.state != State::Ready || !graph.waiters.contains_key(&r) {
            continue;
        }
        seen.clear();
        seen.insert(r);
        stack.push(r);
        let mut best: Option<(u64, usize)> = None;
        while let Some(x) = stack.pop() {
            steps += 1;
            for &y in graph.waiters.get(&x).map_or(&[][..], Vec::as_slice) {
                steps += 1;
                if seen.contains(&y) {
                    continue;
                }
                let (cannot, walked) = cannot_move.of(y, entries, needs, inputs, graph, cyclic);
                steps += walked;
                if cannot {
                    continue;
                }
                seen.insert(y);
                stack.push(y);
                if let Some(place) = entries[y].order.place {
                    let earlier = best.is_none_or(|(current, by)| {
                        place.cmp(&current).then_with(|| {
                            crate::ids::compare_ids(&entries[y].task_id, &entries[by].task_id)
                        }) == std::cmp::Ordering::Less
                    });
                    if earlier {
                        best = Some((place, y));
                    }
                }
            }
        }
        if let Some((place, by)) = best {
            if entry.order.place.is_none_or(|own| place < own) {
                lifts.push((r, place, by));
            }
        }
    }
    for (r, place, by) in lifts {
        entries[r].order.lifted = Some(LiftedPlace {
            place,
            task_id: entries[by].task_id.clone(),
            epic_id: entries[by].epic_id.clone(),
        });
    }
    steps
}

/// A mark that may count: the marked entry and its mark.
type MarkCandidate = (usize, FirstMark);

/// The well-formed marks on open tasks whose record has no error and that
/// stand in no circle, and every other mark as ignored, with why.
fn mark_candidates(
    entries: &[Entry],
    needs: &[TaskNeeds],
    inputs: &[OrderInput],
    circles: &std::collections::HashSet<usize>,
) -> (Vec<MarkCandidate>, Vec<IgnoredMark>) {
    let mut ignored = Vec::new();
    let mut candidates = Vec::new();
    let mut listed = BTreeSet::new();
    for (u, (entry, input)) in entries.iter().zip(inputs).enumerate() {
        let Some(mark) = &input.mark else {
            continue;
        };
        if !listed.insert(entry.task_id.as_str()) {
            continue;
        }
        let refusal = match (&needs[u], entry.state) {
            (_, State::Invalid) => Some(format!("the task record has an error: {}", entry.reason)),
            (TaskNeeds::Invalid(reason), _) => {
                Some(format!("the task record has an error: {reason}"))
            }
            _ if circles.contains(&u) => Some("the task stands in a dependency circle".to_string()),
            _ => None,
        };
        match (mark, refusal) {
            (Err(why), _) => ignored.push(IgnoredMark {
                task_id: entry.task_id.clone(),
                mark: None,
                why: format!("the mark is malformed: {why}"),
            }),
            (Ok(mark), Some(why)) => ignored.push(IgnoredMark {
                task_id: entry.task_id.clone(),
                mark: Some(mark.clone()),
                why,
            }),
            (Ok(mark), None) => candidates.push((u, mark.clone())),
        }
    }
    (candidates, ignored)
}

/// The ready tasks a mark on `marked` reaches: the marked task when it is
/// ready and every ready task it needs, directly or through others, whatever
/// else those wait on; the walk does not pass through a task in a circle.
/// Also returns the waits outside the records on the way, and the steps.
fn mark_walk(
    entries: &[Entry],
    needs: &[TaskNeeds],
    inputs: &[OrderInput],
    graph: &NeedGraph,
    circles: &std::collections::HashSet<usize>,
    marked: usize,
) -> (Vec<usize>, Vec<OutsideWait>, usize) {
    let mut steps = 0usize;
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![marked];
    seen.insert(marked);
    let mut carriers = Vec::new();
    let mut outside = Vec::new();
    while let Some(x) = stack.pop() {
        steps += 1;
        if entries[x].state == State::Ready {
            carriers.push(x);
        } else {
            for reason in &inputs[x].outside {
                outside.push(OutsideWait {
                    task_id: entries[x].task_id.clone(),
                    reason: reason.clone(),
                });
            }
        }
        if circles.contains(&x) {
            continue;
        }
        let TaskNeeds::Unmet(ids) = &needs[x] else {
            continue;
        };
        for id in ids {
            steps += 1;
            match graph.index.get(id) {
                Some(&v) => {
                    if seen.insert(v) {
                        stack.push(v);
                    }
                }
                None => outside.push(OutsideWait {
                    task_id: entries[x].task_id.clone(),
                    reason: format!("needs {id}, which is not an open task here"),
                }),
            }
        }
    }
    outside.sort_by(|left, right| {
        crate::ids::compare_ids(&left.task_id, &right.task_id)
            .then_with(|| left.reason.cmp(&right.reason))
    });
    outside.dedup();
    (carriers, outside, steps)
}

/// The one mark that counts in this repository (paper 4.2): the newest mark
/// that some ready task can carry, by `at`, then by the later id in the
/// repository's own id order (`compare_ids`, which also orders old ids with
/// two number groups). A newer mark that no ready task can carry is named as
/// such and hides nobody. Gives the winning mark to every ready task it
/// reaches ([`mark_walk`]) and returns it with what decided it, the ignored
/// marks and the steps taken.
#[allow(clippy::too_many_lines)]
fn choose_and_carry_mark(
    entries: &mut [Entry],
    needs: &[TaskNeeds],
    inputs: &[OrderInput],
    graph: &NeedGraph,
    circles: &std::collections::HashSet<usize>,
) -> (Option<MarkReport>, Vec<IgnoredMark>, usize) {
    use std::fmt::Write as _;
    let (mut candidates, mut ignored) = mark_candidates(entries, needs, inputs, circles);
    candidates.sort_by(|left, right| {
        right.1.at.cmp(&left.1.at).then_with(|| {
            crate::ids::compare_ids(&entries[right.0].task_id, &entries[left.0].task_id)
        })
    });
    let mut steps = 0usize;
    // Every mark is walked, so the explanation credits only marks that a
    // ready task really carries.
    let mut walked_marks = Vec::new();
    for candidate in candidates {
        let (carriers, outside, walked) =
            mark_walk(entries, needs, inputs, graph, circles, candidate.0);
        steps += walked;
        walked_marks.push((candidate, carriers, outside));
    }
    let sort = |ignored: &mut Vec<IgnoredMark>| {
        ignored.sort_by(|left, right| crate::ids::compare_ids(&left.task_id, &right.task_id));
    };
    let uncarried_why = |outside: &[OutsideWait]| {
        let mut why =
            "no ready task can carry it: neither the task nor a ready task it needs can start"
                .to_string();
        for wait in outside {
            let _ = write!(why, "; {} waits: {}", wait.task_id, wait.reason);
        }
        why
    };
    let Some(position) = walked_marks
        .iter()
        .position(|(_, carriers, _)| !carriers.is_empty())
    else {
        for ((u, other), _, outside) in walked_marks {
            ignored.push(IgnoredMark {
                task_id: entries[u].task_id.clone(),
                mark: Some(other),
                why: uncarried_why(&outside),
            });
        }
        sort(&mut ignored);
        return (None, ignored, steps);
    };
    let ((w, mark), carriers, outside) = walked_marks.remove(position);
    let winner_id = entries[w].task_id.clone();
    // Marks a ready task also carries at the same time: the id order decided.
    let mut tied = Vec::new();
    // Marks no ready task carries that would otherwise have won.
    let (mut newer, mut same_time) = (Vec::new(), Vec::new());
    for ((u, other), other_carriers, other_outside) in walked_marks {
        let id = entries[u].task_id.clone();
        let why = if other_carriers.is_empty() {
            if other.at > mark.at {
                newer.push(id.clone());
            } else if other.at == mark.at && position > 0 {
                same_time.push(id.clone());
            }
            uncarried_why(&other_outside)
        } else if other.at == mark.at {
            tied.push(id.clone());
            format!("the mark on {winner_id} has the same time and comes later in the repository's id order, so it wins")
        } else {
            format!("the later mark on {winner_id} ({}) wins", mark.at)
        };
        ignored.push(IgnoredMark {
            task_id: id,
            mark: Some(other),
            why,
        });
    }
    // A same-time mark without a carrier is named only when its id comes
    // later, so that it would have won with a carrier.
    same_time.retain(|id| crate::ids::compare_ids(id, &winner_id) == std::cmp::Ordering::Greater);
    let mut decided = if tied.is_empty() {
        "the newest mark that a ready task can carry".to_string()
    } else {
        format!(
            "the same time as the mark on {}, which a ready task also carries; {winner_id} comes later in the repository's id order",
            tied.join(", ")
        )
    };
    if !newer.is_empty() {
        let _ = write!(
            decided,
            "; the newer mark on {} has no ready task to carry it",
            newer.join(", ")
        );
    }
    if !same_time.is_empty() {
        let _ = write!(
            decided,
            "; the mark on {} has the same time but no ready task to carry it",
            same_time.join(", ")
        );
    }
    sort(&mut ignored);
    for x in carriers {
        entries[x].order.first = Some(CarriedMark {
            task_id: winner_id.clone(),
            mark: mark.clone(),
        });
    }
    let report = MarkReport {
        task_id: winner_id,
        mark,
        state: entries[w].state,
        outside,
        decided,
    };
    (Some(report), ignored, steps)
}

/// Unmet needs of one open task when waiting counts are requested, and
/// whether the task also waits on something outside the records' task graph
/// (a Blocker, a hold, an unready spec, another line). Tasks with no
/// dependencies or already proven ready, landed or active skip per-edge
/// re-checks.
fn needs_for_open_task(
    repo: &Repository,
    records: &BTreeMap<String, Record>,
    record: &Record,
    reference: &str,
    raw_state: State,
    state: State,
) -> (TaskNeeds, Vec<String>) {
    if state == State::Invalid {
        return (
            TaskNeeds::Invalid("the task record has an error".into()),
            Vec::new(),
        );
    }
    if matches!(raw_state, State::Ready | State::Landed | State::Active) {
        return (TaskNeeds::Unmet(Vec::new()), Vec::new());
    }
    let mut outside: Vec<String> =
        super::work_start::outside_wait(repo, records, &record.id, reference)
            .into_iter()
            .collect();
    if outside.is_empty() && raw_state == State::Blocked {
        outside.push(format!("{} is blocked", record.id));
    }
    if record.depends_on.is_empty() {
        return (TaskNeeds::Unmet(Vec::new()), outside);
    }
    let (needs, edges) = eval_unmet_needs(repo, records, record, reference);
    outside.extend(edges);
    (needs, outside)
}

fn record_epic_progress(epics: &mut BTreeMap<String, EpicProgress>, record: &Record) {
    if let Some(epic) = &record.epic_id {
        let progress = epics.entry(epic.clone()).or_default();
        progress.total += 1;
        progress.complete += usize::from(record.status == "complete");
        progress.cancelled += usize::from(record.status == "cancelled");
    }
}

/// Order entries by state (`Ready` first; within `Ready`, the tasks that carry
/// the `first` mark, then the earliest feature place with tasks without a
/// place last, then most waiting open tasks when computed, then task id
/// number so `TSK-999` precedes `TSK-1000`; other states by task id number),
/// and the landed branch names by id number.
fn sort_backlog(out: &mut Backlog) {
    out.entries.sort_by(|left, right| {
        left.state
            .cmp(&right.state)
            .then_with(|| {
                if left.state == State::Ready {
                    right
                        .order
                        .first
                        .is_some()
                        .cmp(&left.order.first.is_some())
                        .then_with(|| {
                            // No place sorts after every place, whatever
                            // number a place holds.
                            let place = |entry: &Entry| {
                                let place = entry.order.order_place();
                                (place.is_none(), place)
                            };
                            place(left).cmp(&place(right))
                        })
                        .then_with(|| {
                            right
                                .waiting_tasks
                                .unwrap_or(0)
                                .cmp(&left.waiting_tasks.unwrap_or(0))
                        })
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| crate::ids::compare_ids(&left.task_id, &right.task_id))
    });
    out.landed.sort_by(|a, b| crate::ids::compare_ids(a, b));
    out.skipped.sort_by(|left, right| {
        crate::ids::compare_ids(&left.path, &right.path).then_with(|| left.at.cmp(&right.at))
    });
    out.skipped.dedup();
}

/// What a task's state is judged against: the records on one target tip.
struct Judged<'a> {
    repo: &'a Repository,
    records: &'a BTreeMap<String, Record>,
    reference: &'a str,
    tip: git2::Oid,
    line: &'a LandLine,
}

/// The state and reason of one open task, and the landed branches that make
/// it [`State::Landed`]; `None` for a closed task. A damaged `complete` or
/// `cancelled` record still surfaces as [`State::Invalid`] ("Record error") so
/// record corruption is never hidden. Only a task that would otherwise be ready
/// can be finished without its record knowing: a claim, a hold or a missing
/// dependency already keeps it out of the ready list.
fn derive_state(
    on: &Judged<'_>,
    record: &Record,
    claims: &[(GitName, git2::Oid)],
    done: &[GitName],
    unclaimed: bool,
) -> Option<(State, String, Vec<GitName>)> {
    let closed = matches!(record.status.as_str(), "complete" | "cancelled");
    match validate_anchored_task(on.repo, on.records, &record.id, on.reference) {
        Ok(_) if unclaimed => {
            let landed = landed_work_branches(on.repo, on.line, claims, done, on.tip, &record.id);
            Some(if landed.is_empty() {
                (State::Ready, String::new(), landed)
            } else {
                (State::Landed, landed_reason(&record.status), landed)
            })
        }
        Ok(_) => Some((State::Active, String::new(), Vec::new())),
        Err(error) => {
            let state = match error.not_ready() {
                NotReady::Closed => return None,
                NotReady::Invalid => State::Invalid,
                NotReady::Waiting if closed => {
                    for dep in &record.depends_on {
                        if let Err(dep_err) = super::work_start::check_dependency(
                            on.repo,
                            on.records,
                            &record.id,
                            on.reference,
                            dep,
                        ) {
                            if dep_err.not_ready() == NotReady::Invalid {
                                return Some((State::Invalid, dep_err.to_string(), Vec::new()));
                            }
                        }
                    }
                    return None;
                }
                NotReady::Blocked if closed => return None,
                NotReady::Blocked => State::Blocked,
                NotReady::Waiting => State::Waiting,
            };
            Some((state, error.to_string(), Vec::new()))
        }
    }
}

/// The task records that belong to one tip, each with its declared target,
/// without those an earlier tip has `judged`. A record belongs to the tip its
/// own declared target resolves to, whatever spelling it uses.
/// The claim remotes of one tip and the tasks it judges, with their targets.
type Planned<'a> = (BTreeSet<String>, Vec<(&'a Record, String)>);

/// Each tip with the claim tips of the tasks it judges, for one shared read
/// of every target.
fn tip_claims(
    tips: &[Tip],
    planned: &[Planned<'_>],
    scans: &BTreeMap<BTreeSet<String>, WorkBranches>,
) -> Vec<(git2::Oid, Vec<git2::Oid>)> {
    tips.iter()
        .zip(planned)
        .map(|((_, _, tip, _), (remotes, here))| {
            let carried = &scans[remotes];
            let claims = here
                .iter()
                .filter_map(|(record, _)| carried.claims.get(&record.id))
                .flatten()
                .map(|(_, claim)| *claim)
                .collect();
            (*tip, claims)
        })
        .collect()
}

fn tasks_of_tip<'a>(
    records: &'a BTreeMap<String, Record>,
    default: Option<&String>,
    judged: &mut BTreeSet<String>,
    mut resolves_here: impl FnMut(&str) -> bool,
) -> Vec<(&'a Record, String)> {
    let mut here = Vec::new();
    for record in records
        .values()
        .filter(|record| record.kind == RecordKind::Task)
    {
        let Some(declared) = record.integration_target.as_ref().or(default) else {
            continue;
        };
        if resolves_here(declared) && judged.insert(record.id.clone()) {
            here.push((record, declared.clone()));
        }
    }
    here
}

/// The [`backlog`] for a caller that only shows it (`orient` and `status`):
/// the targets and the dependencies on other lines hold mostly the same
/// records, so each blob is opened once for this one view. Does not compute
/// `work next` waiting counts. A caller that writes anything from the answer
/// uses [`backlog`].
///
/// # Errors
///
/// Returns the reason when the repository or a target tip cannot be read.
pub fn backlog_to_show(repo_root: &Path) -> Result<Backlog, String> {
    let _view = super::work_start::records_once();
    compute_backlog(repo_root, false)
}

/// The [`backlog`] for `work next`: shares one record view, counts how many
/// open tasks wait on each ready task (with the same per-edge readiness rules),
/// and orders ready tasks most-waited-on first then by id.
///
/// # Errors
///
/// Returns the reason when the repository or a target tip cannot be read.
pub fn backlog_for_next(repo_root: &Path) -> Result<Backlog, String> {
    let _view = super::work_start::records_once();
    compute_backlog(repo_root, true)
}

/// Compute the backlog from the last-fetched refs. Makes no network call.
/// Every read of a record opens and checks its blob, unless the caller has
/// opened a view of its own ([`backlog_to_show`]).
///
/// The board export asks here and reads only what the clone holds. A partial
/// clone may lack objects a landing check needs, and Git would fetch them, so
/// readiness is not read there at all. `work next`, `status` and `orient`
/// keep the answer 4.3.1 gave in such a clone.
///
/// # Errors
///
/// Returns the reason when the repository or a target tip cannot be read.
#[allow(clippy::too_many_lines)]
pub fn backlog(repo_root: &Path) -> Result<Backlog, String> {
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    if let Some(why) = partial_clone(&repo) {
        return Err(why);
    }
    compute_backlog(repo_root, false)
}

/// What `work next` reads per open task beyond its state, and the order it
/// gives once every task is read.
#[derive(Default)]
struct NextOrder {
    needs: Vec<TaskNeeds>,
    inputs: Vec<OrderInput>,
}

impl NextOrder {
    /// Read one open task's needs, outside waits, mark and feature place;
    /// `states` holds its state before and after a claim makes it active.
    fn read(
        &mut self,
        repo: &Repository,
        records: &BTreeMap<String, Record>,
        record: &Record,
        reference: &str,
        states: (State, State),
    ) -> Order {
        let (needs, outside) =
            needs_for_open_task(repo, records, record, reference, states.0, states.1);
        self.needs.push(needs);
        self.inputs.push(OrderInput {
            outside,
            mark: record.first.clone(),
        });
        Order {
            place: record
                .epic_id
                .as_deref()
                .and_then(|epic| records.get(epic))
                .filter(|epic| epic.kind == RecordKind::Epic)
                .and_then(|epic| epic.place),
            ..Order::default()
        }
    }

    /// Count the waiting work, lift places and carry the mark.
    fn apply(self, out: &mut Backlog) {
        let graph = NeedGraph::new(&out.entries, &self.needs);
        let (_, reached) = waiting_counts(&mut out.entries, &graph);
        let (first, ignored, _) = apply_order(
            &mut out.entries,
            &self.needs,
            &self.inputs,
            &graph,
            &reached,
        );
        out.first = first;
        out.ignored_marks = ignored;
    }
}

#[allow(clippy::too_many_lines)]
fn compute_backlog(repo_root: &Path, with_waiting_counts: bool) -> Result<Backlog, String> {
    let _judgment = history::judgment();
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    let prefixes = work_prefixes(repo_root).map_err(|error| error.to_string())?;
    let default = super::default_work_target(repo_root).map_err(|error| error.to_string())?;
    let mut out = Backlog {
        fetched_at: fetched_at(&repo),
        ..Backlog::default()
    };
    // Each declared target resolved once, as `work start` resolves it.
    let mut resolved = Targets::new(repo_root, &repo);
    let declared = declared_targets(repo_root, &mut out.skipped)?;
    let tips = read_tips(
        &repo,
        &mut resolved,
        declared,
        &mut out.snapshots,
        &mut out.skipped,
    )?;
    let mut resolve = |declared: &str| resolved.resolve(declared);

    let ids: BTreeSet<String> = tips
        .iter()
        .flat_map(|(_, _, _, records)| records.keys().cloned())
        .collect();
    let mut scans = BTreeMap::new();
    let mut judged = BTreeSet::new();
    // The tasks and claims of every tip first, so that the branches of all
    // tips are read together, with one process however many lines there are.
    let mut planned = Vec::with_capacity(tips.len());
    for (target, reference, tip, records) in &tips {
        let remotes = claim_remotes(&repo, repo_root, Some(target))?;
        scope_scan(&mut scans, &repo, &prefixes, &ids, remotes.clone())?;
        let here = tasks_of_tip(
            records,
            default.as_ref(),
            &mut judged,
            |declared| matches!(resolve(declared), Ok(Some((seen, oid))) if seen == *reference && oid == *tip),
        );
        planned.push((remotes, here));
    }
    let mut landings = Landings::new(&repo, repo_root);
    landings.prepare_all(tip_claims(&tips, &planned, &scans));
    // Then each tip's tasks are judged one by one.
    let mut next = with_waiting_counts.then(NextOrder::default);
    for ((_, reference, tip, records), (remotes, here)) in tips.iter().zip(planned) {
        let carried = &scans[&remotes];
        let land_line = LandLine::new();
        for (record, declared) in here {
            record_epic_progress(&mut out.epics, record);
            let claims = carried
                .claims
                .get(&record.id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let (names, done) = split_landed(claims, |claim| landings.landed(claim, *tip));
            // The report shows names; the decisions above used exact bytes.
            out.landed
                .extend(done.iter().map(|name| name.display().to_string()));
            let (branch_names, names): (Vec<String>, Vec<String>) = names
                .iter()
                .map(|name| (exact_text(name), name.display().to_string()))
                .unzip();
            if names.len() > 1 {
                out.conflicts.insert(record.id.clone(), names.clone());
            }
            let judged_on = Judged {
                repo: &repo,
                records,
                reference,
                tip: *tip,
                line: &land_line,
            };
            let Some((raw_state, reason, landed_work)) =
                derive_state(&judged_on, record, claims, &done, names.is_empty())
            else {
                continue;
            };
            // A claim on a waiting task makes it active; a Blocker or an
            // invalid record keeps precedence over any branch, which is still
            // listed with the entry.
            let state = if raw_state == State::Waiting && !names.is_empty() {
                State::Active
            } else {
                raw_state
            };
            let order = next.as_mut().map_or_else(Order::default, |next| {
                next.read(&repo, records, record, reference, (raw_state, state))
            });
            out.entries.push(Entry {
                task_id: record.id.clone(),
                title: record.title.clone(),
                epic_id: record.epic_id.clone(),
                target: declared.clone(),
                state,
                reason,
                branches: names,
                branch_names,
                landed_branches: landed_work
                    .iter()
                    .map(|name| name.display().to_string())
                    .collect(),
                landed_branch_names: landed_work.iter().map(exact_text).collect(),
                informational_branches: carried.information(&record.id, reference),
                waiting_tasks: None,
                order,
            });
        }
    }
    if let Some(next) = next {
        next.apply(&mut out);
    }
    sort_backlog(&mut out);
    out.landed.dedup();
    Ok(out)
}

/// A task's state as its target tip holds it: the record status on the
/// ref its declared target resolves to, never a feature branch's copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetTask {
    /// `todo`, `blocked`, `complete` or `cancelled`, as the target holds it.
    pub status: String,
    /// The record's hidden identity on the target, when it carries one.
    pub uid: Option<String>,
    /// The declared target (`main`, `integration/EPC-NNN-<slug>`).
    pub target: String,
    /// The ref read (`origin/main`).
    pub reference: String,
    /// The tip commit read.
    pub tip: String,
    /// A visible, unlanded branch carries the task (claimed, advisory).
    pub claimed: bool,
    /// Complete with an acceptance block that passes the structural
    /// acceptance rules against the record's criteria, on this tip, and
    /// bound to its reviewed commit as CI binds a completion.
    pub accepted: bool,
}

/// Whether a bare branch name is a landing line: `main`, `master` or an
/// `integration/` line. Nothing is stripped: `fix/main` is a work branch.
#[must_use]
pub fn is_landing_target(name: &str) -> bool {
    crate::ids::inventory::is_landing_branch(name)
}

/// The integration lines the default work target's records name: every
/// task's declared `integration/` target there, as a bare branch name. An
/// `integration/` line counts as a landing line only when it is one of
/// these, so a line someone made up and pushed, even under a real epic
/// number, is not one. Empty when the default target cannot be read.
fn default_tip_lines(repo_root: &Path, repo: &Repository) -> BTreeSet<String> {
    let Ok(Some(default)) = super::default_work_target(repo_root) else {
        return BTreeSet::new();
    };
    let Ok(Some((_, tip))) = resolve_target(repo_root, repo, &default) else {
        return BTreeSet::new();
    };
    let remotes: Vec<String> = repo
        .remotes()
        .map(|names| {
            (0..names.len())
                .filter_map(|index| names.get(index).ok().flatten().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    repo.find_commit(tip)
        .and_then(|commit| commit.tree())
        .ok()
        .and_then(|tree| records_from_tree(repo, &tree).ok())
        .map(|records| {
            records
                .values()
                .filter(|record| record.kind == RecordKind::Task)
                .filter_map(|record| record.integration_target.as_deref())
                .map(|declared| {
                    let name = declared
                        .strip_prefix("refs/remotes/")
                        .or_else(|| declared.strip_prefix("refs/heads/"))
                        .unwrap_or(declared);
                    // Only a configured remote's name is a prefix to drop.
                    remotes
                        .iter()
                        .find_map(|remote| {
                            name.strip_prefix(remote.as_str())
                                .and_then(|rest| rest.strip_prefix('/'))
                        })
                        .unwrap_or(name)
                        .to_string()
                })
                .filter(|name| name.starts_with(crate::hooks::policy::INTEGRATION_BRANCH_PREFIX))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether a bare branch name is a landing line this project recognises:
/// `main`, `master`, or an `integration/` line the default target's records
/// name as a task's target.
#[must_use]
pub fn is_recognised_landing(name: &str, lines: &BTreeSet<String>) -> bool {
    matches!(name, "main" | "master") || lines.contains(name)
}

/// The integration lines a pull request base or a task target may name,
/// for the observer.
///
/// # Errors
///
/// Returns the reason when the repository cannot be opened.
pub fn landing_lines(repo_root: &Path) -> Result<BTreeSet<String>, String> {
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    Ok(default_tip_lines(repo_root, &repo))
}

/// The task record with `task_id` (and, when known, `uid`) at `commit`,
/// read only at the paths the established record reader accepts
/// (`record_kind_for_tree_path`): `project-management/tasks/ID.md` or
/// `project-management/epics/<epic>/tasks/ID.md`. A file elsewhere is
/// never the record; a record whose UID differs is another record.
fn task_record_at(
    repo: &Repository,
    commit: &str,
    task_id: &str,
    uid: Option<&str>,
) -> Option<Record> {
    let tree = git2::Oid::from_str(commit)
        .and_then(|oid| repo.find_commit(oid))
        .and_then(|commit| commit.tree())
        .ok()?;
    let file = format!("{task_id}.md");
    let mut paths = vec![format!("project-management/tasks/{file}")];
    if let Ok(epics) = tree.get_path(Path::new("project-management/epics")) {
        if let Some(epics) = epics
            .to_object(repo)
            .ok()
            .and_then(|object| object.into_tree().ok())
        {
            for epic in &epics {
                if let Ok(name) = epic.name() {
                    paths.push(format!("project-management/epics/{name}/tasks/{file}"));
                }
            }
        }
    }
    paths.into_iter().find_map(|path| {
        super::work_start::record_kind_for_tree_path(&path)
            .filter(|kind| *kind == RecordKind::Task)?;
        let entry = tree.get_path(Path::new(&path)).ok()?;
        let blob = repo.find_blob(entry.id()).ok()?;
        let record =
            parse_record(std::str::from_utf8(blob.content()).ok()?, RecordKind::Task).ok()?;
        (record.id == task_id && uid.is_none_or(|uid| record.uid.as_deref() == Some(uid)))
            .then_some(record)
    })
}

/// The commits of `tip`'s first-parent line that change anything under
/// `project-management/` against their first parent, newest first, each
/// with all its parents, read through Git with replace refs and grafts
/// disabled. `None` when the history cannot be read.
fn first_parent_record_changes(
    repo_root: &Path,
    tip: git2::Oid,
) -> Option<Vec<(String, Vec<String>)>> {
    let output = crate::git::judging_command()
        .arg("-C")
        .arg(repo_root)
        .args([
            "--no-replace-objects",
            "-c",
            "core.commitGraph=false",
            "-c",
            "core.useReplaceRefs=false",
            "log",
            "--first-parent",
            "--format=%H %P",
        ])
        .arg(tip.to_string())
        .args(["--", "project-management"])
        .env(
            "GIT_GRAFT_FILE",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut ids = line.split(' ');
                let commit = ids.next()?.to_string();
                Some((commit, ids.map(str::to_string).collect()))
            })
            .collect(),
    )
}

/// A record's completion state: complete or not, the reviewed commit of
/// its valid active acceptance block, and that block's whole text (so any
/// change to the block while complete is a new transition).
type Completion = (bool, Option<String>, Option<String>);

fn completion_of(record: Option<&Record>) -> Completion {
    match record {
        Some(record) if record.status == "complete" => {
            (true, record.reviewed.clone(), record.acceptance.clone())
        }
        _ => (false, None, None),
    }
}

/// Whether the task's current completion on `tip` is bound to its review
/// as its landing gate bound it. The design (`target/build-TSK-422.md`,
/// round 5):
///
/// 1. The record is found only through the reader's layouts and its UID.
/// 2. The current completion is the newest transition on `tip`'s
///    first-parent line: a commit whose record, against its first parent's,
///    goes from not complete to complete, or changes its acceptance block
///    while complete. A move that leaves both unchanged is no transition.
/// 3. A direct transition C is judged at C; a merge M at the head it
///    brought in, M's second parent, which must hold the same completion as
///    M (otherwise the merge edited the record and M is judged as a direct
///    transition, which cannot bind). The reviewed commit must be on the
///    judged head's first-parent line and must not hold the task complete,
///    and
///    `completions_in_range(reviewed, head)` must report no finding for the
///    task. For a merge, M must be the clean re-merge of its parents, and
///    no reopen of the task may lie on the first-parent line between the
///    reviewed commit and M. After the completion, the criteria check a
///    pull request gets, over the range to `tip`, must report nothing for
///    the task.
/// 4. A reopen after the transition voids it; since `tip` holds the task
///    complete, any later reopen is followed by a newer transition, which
///    is the one judged.
#[allow(clippy::too_many_lines)]
fn completion_bound(
    repo_root: &Path,
    repo: &Repository,
    tip: git2::Oid,
    task_id: &str,
    uid: Option<&str>,
) -> bool {
    use super::acceptance::{completions_in_range, Criteria, RunBases};
    let Some(changes) = first_parent_record_changes(repo_root, tip) else {
        return false;
    };
    let state = |commit: &str| completion_of(task_record_at(repo, commit, task_id, uid).as_ref());
    // Rule 2: the newest transition.
    let Some((index, transition, parents)) =
        changes
            .iter()
            .enumerate()
            .find_map(|(index, (commit, parents))| {
                let now = state(commit);
                let before = parents
                    .first()
                    .map_or((false, None, None), |parent| state(parent));
                let transition = now.0 && (!before.0 || before.1 != now.1 || before.2 != now.2);
                transition.then(|| (index, commit.clone(), parents.clone()))
            })
    else {
        return false;
    };
    let (complete, Some(reviewed), _) = state(&transition) else {
        return false;
    };
    if !complete {
        return false;
    }
    // Rule 3: the head its landing gate judged.
    let head = match parents.get(1) {
        Some(second) if state(second) == state(&transition) => {
            // A merge passes on its second parent's proof only when it is
            // the clean re-merge of its parents, as the landing gate
            // requires: an edited, conflicted or unreadable merge landed a
            // result nobody reviewed.
            let clean = git2::Oid::from_str(&transition)
                .and_then(|oid| repo.find_commit(oid))
                .ok()
                .map(|merge| super::acceptance::is_clean_remerge(repo, &merge));
            if !matches!(clean, Some(Ok(true))) {
                return false;
            }
            // Rule 3 for a merge: no reopen of the task on the first-parent
            // line between the reviewed commit and the merge.
            for (commit, parents) in &changes[index + 1..] {
                // Past the reviewed commit's own history: done. An ancestry
                // that cannot be read is no proof.
                match crate::git::commit_reachable_from(
                    repo_root,
                    commit,
                    std::slice::from_ref(&reviewed),
                ) {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => return false,
                }
                let before = parents
                    .first()
                    .map_or((false, None, None), |parent| state(parent));
                if before.0 && !state(commit).0 {
                    return false;
                }
            }
            second.clone()
        }
        _ => transition.clone(),
    };
    let Ok(review) = git2::Oid::from_str(&reviewed).and_then(|oid| repo.find_commit(oid)) else {
        return false;
    };
    // The reviewed commit must be on the judged head's first-parent line,
    // as a pull request's own range has it: a review that reaches the head
    // only through a merged side line binds nothing there.
    let (Ok(head_line), Ok(review_line)) =
        (git2::Oid::from_str(&head), git2::Oid::from_str(&reviewed))
    else {
        return false;
    };
    if on_first_parent_line(repo, head_line, review_line) != Some(true) {
        return false;
    }
    if completion_of(task_record_at(repo, &review.id().to_string(), task_id, uid).as_ref()).0 {
        return false;
    }
    let Ok(head_oid) = git2::Oid::from_str(&head) else {
        return false;
    };
    let bound = match completions_in_range(
        repo,
        &reviewed,
        &head,
        Some(tip),
        &Criteria::Frozen,
        &RunBases::new([tip, head_oid]),
        None,
        &[],
    ) {
        Ok(findings) => !findings
            .iter()
            .any(|finding| !finding.note && finding.message.starts_with(task_id)),
        Err(_) => false,
    };
    if !bound {
        return false;
    }
    // After the completion, the record's criteria stay as the landing gate
    // keeps them: the same criteria check a pull request gets, with its
    // correction route for a completed task, over the range from the
    // completion to the tip. Any finding for this task voids the proof.
    if transition != tip.to_string() {
        let criteria = super::acceptance::task_criteria(repo_root, &transition, task_id, false)
            .unwrap_or(Criteria::Frozen);
        match super::acceptance::pull_request_findings(
            repo_root,
            &transition,
            &tip.to_string(),
            &criteria,
        ) {
            Ok(findings) => {
                if findings
                    .iter()
                    .any(|finding| !finding.note && finding.message.starts_with(task_id))
                {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

/// Every task's state on its own target tip, from the refs as last fetched.
/// Only a landing line counts as a target (a configured remote's tracking
/// ref of `main`, `master` or an epic's integration line): a record that
/// declares a work branch or a local-only line is left out, and a task that
/// two landing tips each hold as their own is left out as ambiguous rather
/// than judged by the first name. The remote is chosen by this reader's own
/// rule (see `tracking` below), which differs from `work start`'s. Makes no
/// network call and writes nothing. The coordination ledger calls this only
/// within its bounded record observer, and saves what it observes: so this
/// reads every record itself, also inside a view that is open around it.
///
/// # Errors
///
/// Returns the reason when the repository or a target tip cannot be read.
#[allow(clippy::too_many_lines)]
pub fn target_tasks(repo_root: &Path) -> Result<BTreeMap<String, TargetTask>, String> {
    let _own_reads = super::work_start::records_anew();
    let _judgment = history::judgment();
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    let default = super::default_work_target(repo_root).map_err(|error| error.to_string())?;
    let lines = default_tip_lines(repo_root, &repo);
    // A declared target as the one remote-tracking ref it names:
    // `origin/main` is origin's `main` and a bare name is `origin`'s. Unlike
    // `work start`, a local branch's upstream never chooses the remote.
    // Another remote never stands in, and a target whose tracking ref is
    // absent stays unknown.
    let tracking = |declared: &str| -> Option<(String, String)> {
        let name = declared
            .strip_prefix("refs/remotes/")
            .or_else(|| declared.strip_prefix("refs/heads/"))
            .unwrap_or(declared);
        // A target that names a configured remote reads that remote; a bare
        // name reads `origin`, the remote `target_fetch_remote` takes for a
        // target with no local branch. A local branch's upstream setting is
        // mutable local state and never chooses the remote here.
        let named = target_fetch_remote(&repo, declared)
            .ok()
            .flatten()
            .filter(|remote| name.starts_with(&format!("{remote}/")));
        let remote = named.unwrap_or_else(|| "origin".to_string());
        let branch = name
            .strip_prefix(remote.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(name)
            .to_string();
        repo.find_remote(&remote).ok()?;
        is_recognised_landing(&branch, &lines)
            .then(|| (format!("refs/remotes/{remote}/{branch}"), branch))
    };
    // This reader still refuses on a record it cannot read; only the lists
    // that show work leave such a record out.
    let mut unreadable = Vec::new();
    let declared = declared_targets(repo_root, &mut unreadable)?;
    if let Some(record) = unreadable.first() {
        return Err(format!("{}: {}", record.path, record.reason));
    }
    let landing: BTreeSet<(String, String)> = declared
        .iter()
        .chain(default.iter())
        .filter_map(|declared| tracking(declared))
        .collect();
    let active: BTreeSet<String> = backlog(repo_root)
        .map(|backlog| {
            backlog
                .in_state(State::Active)
                .map(|entry| entry.task_id.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut parsed: BTreeMap<git2::Oid, Rc<BTreeMap<String, Record>>> = BTreeMap::new();
    let mut out: BTreeMap<String, TargetTask> = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    // Only the remote-tracking refs of configured remotes are read: a
    // completion counts on a line the remote holds, never on a local branch.
    for (reference, branch) in &landing {
        {
            let Ok(commit) = repo
                .find_reference(reference)
                .and_then(|found| found.peel_to_commit())
            else {
                continue;
            };
            let tip = commit.id();
            let tree = commit.tree().map_err(|error| error.to_string())?;
            let records = if let Some(records) = parsed.get(&tree.id()) {
                Rc::clone(records)
            } else {
                let records =
                    Rc::new(records_from_tree(&repo, &tree).map_err(|error| error.to_string())?);
                parsed.insert(tree.id(), Rc::clone(&records));
                records
            };
            for record in records
                .values()
                .filter(|record| record.kind == RecordKind::Task)
            {
                let Some(declared) = record
                    .integration_target
                    .clone()
                    .or_else(|| default.clone())
                else {
                    continue;
                };
                if tracking(&declared).as_ref().map(|(seen, _)| seen) != Some(reference) {
                    continue;
                }
                if let Some(seen) = out.get(&record.id) {
                    if seen.tip != tip.to_string() {
                        ambiguous.insert(record.id.clone());
                    }
                    continue;
                }
                out.insert(
                    record.id.clone(),
                    TargetTask {
                        status: record.status.clone(),
                        uid: record.uid.clone(),
                        target: branch.clone(),
                        reference: shown(reference),
                        tip: tip.to_string(),
                        claimed: active.contains(&record.id),
                        accepted: record.reviewed.is_some()
                            && completion_bound(
                                repo_root,
                                &repo,
                                tip,
                                &record.id,
                                record.uid.as_deref(),
                            ),
                    },
                );
            }
        }
    }
    for id in ambiguous {
        out.remove(&id);
    }
    Ok(out)
}

/// What `work claim` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub branch: String,
    pub from: String,
    pub pushed: bool,
    /// Unrelated remote branches visible in the last-fetched refs.
    pub informational_branches: Vec<String>,
    /// Title words left out of the name (`git.branch_name_omit_words`).
    pub omitted_words: Vec<String>,
}

/// `git <args>` with its output as exact bytes.
fn git_bytes(repo_root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = history::command()
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(crate::git::remote_query::display_urls(
            String::from_utf8_lossy(&out.stderr).trim(),
        ))
    }
}

/// Why the repository is a partial clone, whose missing objects Git would
/// fetch on demand: `extensions.partialClone`, or a remote marked
/// `promisor`. `None` when every object is meant to be here. A config that
/// cannot be read counts as partial, so the answer fails closed.
fn partial_clone(repo: &Repository) -> Option<String> {
    let Ok(config) = repo.config() else {
        return Some("the repository config cannot be read, so readiness is not read".to_string());
    };
    if config.get_string("extensions.partialclone").is_ok() {
        return Some(
            "this is a partial clone (extensions.partialClone): objects may be missing here, so readiness is not read"
                .to_string(),
        );
    }
    let Ok(mut entries) = config.entries(Some("remote\\..*\\.promisor")) else {
        return Some("the repository config cannot be read, so readiness is not read".to_string());
    };
    while let Some(entry) = entries.next() {
        let Ok(entry) = entry else {
            return Some(
                "the repository config cannot be read, so readiness is not read".to_string(),
            );
        };
        if entry
            .value()
            .is_ok_and(|value: &str| value.eq_ignore_ascii_case("true"))
        {
            return Some(format!(
                "this is a partial clone ({} is true): objects may be missing here, so readiness is not read",
                entry.name().unwrap_or("remote.<name>.promisor")
            ));
        }
    }
    None
}

#[cfg(test)]
thread_local! {
    /// How many Git processes landing verdicts have started on this thread.
    pub(super) static SPAWNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn git(repo_root: &Path, args: &[&str]) -> Result<String, String> {
    #[cfg(test)]
    SPAWNS.with(|spawns| spawns.set(spawns.get() + 1));
    let out = history::command()
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if out.status.success() {
        let text = String::from_utf8(out.stdout).map_err(|error| error.to_string())?;
        Ok(text.strip_suffix('\n').unwrap_or(&text).to_string())
    } else {
        Err(crate::git::remote_query::display_urls(
            String::from_utf8_lossy(&out.stderr).trim(),
        ))
    }
}

/// Claim `task_id` (R-23): fetch the remote its target resolves through,
/// and `origin`, then resolve the target again exactly as `work start` does
/// and judge the task in the new-claim context on that tip; refuse when a
/// branch already carries its id (visible here, or listed on `origin` or the
/// target's remote); then create `task/<id>-<slug>` from that tip and
/// publish it to `origin` create-only. The pushed branch is an advisory mark
/// that others see; nothing depends on it being exclusive.
///
/// # Errors
///
/// Returns the reason the task cannot be claimed or git refused a step.
pub fn claim(repo_root: &Path, task_id: &str) -> Result<Claim, String> {
    claim_on(repo_root, task_id, &[])
}

/// A review answer's cache key: branch and revision. A branch name carries
/// one task id (`PinBranches::read`), so the pair fixes the record path the
/// answer judges.
type ReviewKey = (String, String);

/// The reads behind `work next`'s reviewed-stack hints, made once per
/// invocation and shared by every waiting task: the branches by the task id
/// they carry, each target and tree's records, and each review answer.
pub struct StackHints {
    repo: Repository,
    branches: Option<super::work_start::PinBranches>,
    targets: BTreeMap<String, Result<git2::Oid, String>>,
    records: BTreeMap<git2::Oid, Result<Rc<BTreeMap<String, Record>>, String>>,
    reviews: std::cell::RefCell<BTreeMap<ReviewKey, Result<bool, String>>>,
}

impl StackHints {
    /// Open the repository at `root`.
    ///
    /// # Errors
    /// Returns the reason the repository cannot be opened.
    pub fn new(root: &Path) -> Result<Self, String> {
        Ok(Self {
            repo: Repository::discover(root).map_err(|error| error.to_string())?,
            branches: None,
            targets: BTreeMap::new(),
            records: BTreeMap::new(),
            reviews: std::cell::RefCell::default(),
        })
    }

    fn target_tip(&mut self, root: &Path, target: &str) -> Result<git2::Oid, String> {
        let repo = &self.repo;
        self.targets
            .entry(target.to_string())
            .or_insert_with(|| {
                resolve_target(root, repo, target)?
                    .map(|(_, tip)| tip)
                    .ok_or_else(|| "target is unavailable".to_string())
            })
            .clone()
    }

    fn records_at(&mut self, tip: git2::Oid) -> Result<Rc<BTreeMap<String, Record>>, String> {
        let repo = &self.repo;
        self.records
            .entry(tip)
            .or_insert_with(|| {
                let tree = repo
                    .find_commit(tip)
                    .and_then(|c| c.tree())
                    .map_err(|error| error.to_string())?;
                records_from_tree(repo, &tree)
                    .map(Rc::new)
                    .map_err(|error| error.to_string())
            })
            .clone()
    }

    /// A prospective reviewed stack for a waiting task, without mutating
    /// refs: the `TSK-NNN@<sha>` pins that would start it. `lookup` is asked
    /// once per branch and revision.
    ///
    /// # Errors
    /// Refuses missing review evidence, ambiguous tips or ordinary readiness failures.
    pub fn hint(
        &mut self,
        root: &Path,
        task_id: &str,
        target: &str,
        lookup: &super::work_start::ReviewLookup<'_>,
    ) -> Result<Vec<String>, String> {
        use super::work_start::{reviewed_pins_in, stack_base_in, PinBranches};
        let target_tip = self.target_tip(root, target)?;
        let records = self.records_at(target_tip)?;
        let task = records.get(task_id).ok_or("task not on target")?;
        let mut values = Vec::new();
        for dependency in &task.depends_on {
            if dependency.kind != super::deps::DependencyKind::Code
                || records
                    .get(&dependency.id)
                    .is_some_and(|r| r.status == "complete")
            {
                continue;
            }
            let tips =
                PinBranches::once(&mut self.branches, &self.repo)?.tips_of(&dependency.id)?;
            if tips.len() != 1 {
                return Err("predecessor has no unique visible tip".into());
            }
            values.push(format!(
                "{}@{}",
                dependency.id,
                tips.first().ok_or("predecessor has no tip")?
            ));
        }
        if values.is_empty() {
            return Err("no unlanded code dependencies".into());
        }
        // Only whether every pin holds matters here, so review evidence is
        // checked before the pinned tree is read. The answer is cached per
        // branch and revision: a branch name carries one task id, so the
        // pair fixes the record path `covers` judges.
        let mut pins = Vec::new();
        for value in &values {
            let task = value.split_once('@').map_or("", |(task, _)| task);
            let reviewed =
                |branch: &str, sha: &str, covers: &super::work_start::ReviewCovers<'_>| {
                    self.reviews
                        .borrow_mut()
                        .entry((branch.to_string(), sha.to_string()))
                        .or_insert_with(|| lookup(branch, sha, covers))
                        .clone()
                };
            let held = reviewed_pins_in(
                &self.repo,
                &mut self.branches,
                std::slice::from_ref(value),
                &reviewed,
                true,
            )?;
            if pins.iter().any(|(seen, _)| *seen == task) {
                return Err(format!("duplicate --on pin for {task}"));
            }
            pins.extend(held.into_iter().map(|pin| (task, pin)));
        }
        let pins: Vec<_> = pins.into_iter().map(|(_, pin)| pin).collect();
        let tip =
            stack_base_in(&self.repo, &mut self.branches, &pins)?.ok_or("no prospective base")?;
        let records = self.records_at(tip)?;
        super::work_start::validate_anchored_task_in(
            &self.repo,
            &records,
            task_id,
            target,
            &pins,
            &mut self.branches,
        )
        .map_err(|error| error.to_string())?;
        Ok(values)
    }
}

fn origin_available(result: Result<git2::Remote<'_>, git2::Error>) -> Result<bool, String> {
    match result {
        Ok(_) => Ok(true),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(format!("cannot read origin remote: {error}")),
    }
}

fn claim_target(root: &Path, task_id: &str) -> Result<Option<String>, String> {
    // A visible record owns its declaration; use the shared target resolver.
    if let Some(target) =
        super::declared_work_target(root, task_id).map_err(|error| error.to_string())?
    {
        return Ok(Some(target));
    }
    let repo = Repository::discover(root).map_err(|e| e.to_string())?;
    let mut targets = BTreeSet::new();
    for reference in repo
        .references_glob("refs/remotes/*")
        .map_err(|e| e.to_string())?
    {
        let reference = reference.map_err(|error| error.to_string())?;
        // OS text rule (issue 79): the name is only compared with a declared
        // target, which is valid text in a record, so a name that is not valid
        // UTF-8 can never be that target and is skipped.
        let reference_name = crate::git::name::reference_name(&reference);
        let Ok(name) = reference_name.rule_text() else {
            continue;
        };
        if name.ends_with("/HEAD") {
            continue;
        }
        let tree = reference
            .peel_to_tree()
            .map_err(|error| error.to_string())?;
        let records = records_from_tree(&repo, &tree).map_err(|e| e.to_string())?;
        if let Some(target) = records
            .get(task_id)
            .and_then(|r| r.integration_target.as_ref())
        {
            let branch = name
                .strip_prefix("refs/remotes/")
                .and_then(|s| s.split_once('/'))
                .map(|(_, b)| b);
            if branch == Some(super::work_start::logical_target(target)) {
                let preferred = match target_fetch_remote(&repo, target)? {
                    Some(remote) => Some(remote),
                    None => origin_available(repo.find_remote("origin"))?.then(|| "origin".into()),
                };
                let remote = name
                    .strip_prefix("refs/remotes/")
                    .and_then(|s| s.split_once('/'))
                    .map(|(r, _)| r);
                if preferred
                    .as_deref()
                    .is_none_or(|preferred| remote == Some(preferred))
                {
                    targets.insert(name.to_string());
                }
            }
        }
    }
    if targets.len() > 1 {
        return Err(format!(
            "{task_id} has ambiguous fetched targets: {targets:?}"
        ));
    }
    Ok(targets.into_iter().next())
}

/// Refresh the refs used to resolve a claim before looking up review pins.
///
/// # Errors
/// Reports target or fetch errors without creating a claim. A task with no
/// visible record is not an error here: its caller reports that finding.
pub fn refresh_claim(repo_root: &Path, task_id: &str) -> Result<(), String> {
    refresh_claim_counted(repo_root, task_id).map(|_| ())
}

/// [`refresh_claim`], returning how many remotes it fetched, so a caller
/// can report whether a fetch ran (TSK-1796).
///
/// # Errors
/// As [`refresh_claim`]. A fetch that fails part of the way returns its
/// error, and how much was fetched before it is not known.
pub fn refresh_claim_counted(repo_root: &Path, task_id: &str) -> Result<usize, String> {
    let mut fetched = 0usize;
    // OS text rule (issue 79): a remote is fetched by name, and a name that is
    // not valid UTF-8 cannot be given to git as text, so claim refresh refuses
    // before it fetches anything, never fetching a lookalike remote.
    let remotes: Vec<String> = {
        let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
        crate::git::name::remote_names(&repo)
            .map_err(|error| error.to_string())?
            .iter()
            .map(|remote| {
                remote.rule_text().map(str::to_string).map_err(|error| {
                    format!(
                        "cannot refresh claims: a remote name is not valid UTF-8 ({})",
                        error.display()
                    )
                })
            })
            .collect::<Result<_, _>>()?
    };
    if super::declared_work_target(repo_root, task_id)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        for remote in &remotes {
            fetch_for_admission(repo_root, remote)?;
            fetched += 1;
        }
    }
    // No visible record: every remote was fetched above. The missing record
    // is a planning finding the caller reports at its policy level; `claim`
    // refuses it and `start` follows `git.work_planning` (AC-2).
    let Some(declared) = claim_target(repo_root, task_id)? else {
        return Ok(fetched);
    };
    let has_origin = remotes.iter().any(|remote| remote == "origin");
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    // Fetch the remote the target resolves through (never substituting
    // origin for it), and origin, where claims are published.
    let target_remote = target_fetch_remote(&repo, &declared)?
        .filter(|remote| remotes.iter().any(|known| known == remote));
    let mut fetch: Vec<&str> = target_remote.as_deref().into_iter().collect();
    if has_origin && !fetch.contains(&"origin") {
        fetch.push("origin");
    }
    let mut refreshed: BTreeSet<_> = fetch.iter().map(|r| (*r).to_string()).collect();
    for remote in fetch {
        fetch_for_admission(repo_root, remote)?;
        fetched += 1;
    }
    // Discover code sources from the freshly fetched target, never the ledger.
    let (_, tip) = super::claim_base::source(&repo, &declared)?;
    let tree = repo
        .find_commit(tip)
        .and_then(|c| c.tree())
        .map_err(|e| e.to_string())?;
    let records = records_from_tree(&repo, &tree).map_err(|e| e.to_string())?;
    for dep in records.get(task_id).into_iter().flat_map(|r| &r.depends_on) {
        if dep.kind != super::deps::DependencyKind::Code {
            continue;
        }
        if let Some(line) = records
            .get(&dep.id)
            .and_then(|r| r.integration_target.as_deref())
        {
            if let Some(remote) = target_fetch_remote(&repo, line)? {
                if remotes.contains(&remote) && refreshed.insert(remote.clone()) {
                    fetch_for_admission(repo_root, &remote)?;
                    fetched += 1;
                }
            }
        }
    }
    Ok(fetched)
}

fn fetch_for_admission(root: &Path, remote: &str) -> Result<(), String> {
    let repo = Repository::discover(root).map_err(|e| e.to_string())?;
    let last = fetched_at(&repo).unwrap_or_else(|| "unknown".into());
    git(root, &["fetch", "--prune", "--quiet", "--", remote]).map_err(|error| {
        format!("fetch {remote} failed (last fetch before this attempt: {last}): {error}")
    })?;
    Ok(())
}

/// The head commit, the new standalone record and the checked-out branch
/// that a claim renames, read from one HEAD read whose errors refuse.
fn standalone_claim_base(
    root: &Path,
    repo: &Repository,
    task_id: &str,
    target: git2::Oid,
) -> Result<Option<(git2::Oid, Record, crate::git::GitName)>, String> {
    let reference = repo.head().map_err(|error| error.to_string())?;
    let current = crate::git::name::reference_shorthand(&reference);
    let head = reference
        .peel_to_commit()
        .map_err(|error| error.to_string())?;
    let here = records_from_tree(repo, &head.tree().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    let Some(task) = here.get(task_id).filter(|task| task.epic_id.is_none()) else {
        return Ok(None);
    };
    if crate::hooks::policy::Policy::load(root)?
        .git
        .branch_is_protected_name(&current)
    {
        return Err("a protected branch cannot be renamed into a task claim".into());
    }
    // The branch of an earlier claim is judged against the base recorded for
    // it, so a target that moved on does not block the repeat of its push.
    let claimed = super::claim_base::claimed_branch(repo, task_id)?
        .is_some_and(|branch| GitName::from_text(&branch) == current);
    if !claimed {
        require_target(repo, head.id(), target)?;
    }
    Ok(Some((head.id(), task.clone(), current)))
}

/// Refuse a standalone branch at `head` that lacks its current `target`.
fn require_target(repo: &Repository, head: git2::Oid, target: git2::Oid) -> Result<(), String> {
    if head == target
        || history::descendant_of(repo, head, target).map_err(|error| error.to_string())?
    {
        return Ok(());
    }
    Err("the standalone branch must contain its current target".into())
}

/// What this clone already holds of the branch a claim would create.
enum EarlierClaim {
    /// No local branch of that name with a recorded claim on the same
    /// reviewed pins.
    None,
    /// The unpushed branch as its recorded claim left it: its tip and base.
    Untouched(git2::Oid, super::claim_base::Base),
    /// The branch is not what an unpushed claim left: it has changed, or the
    /// claim was published or released since.
    Changed,
}

/// Read what an earlier claim of `task_id` left on `branch` here. A claim
/// whose push failed keeps its mark at the commit to push. That is the
/// recorded base, or for a standalone claim the commit that adds the task's
/// record, and nothing else, on that base.
fn earlier_claim(
    repo: &Repository,
    repo_root: &Path,
    task_id: &str,
    branch: &str,
    declared: &str,
    pins: &[String],
) -> Result<EarlierClaim, String> {
    let tip = match repo.find_reference(&format!("refs/heads/{branch}")) {
        Ok(reference) => reference
            .peel_to_commit()
            .map_err(|error| error.to_string())?,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(EarlierClaim::None),
        Err(error) => return Err(error.to_string()),
    };
    let Some(base) = super::claim_base::recorded(repo_root, task_id, branch, declared)? else {
        return Ok(EarlierClaim::None);
    };
    if base.pins != pins {
        return Ok(EarlierClaim::None);
    }
    let start = git2::Oid::from_str(&base.revision).map_err(|error| error.to_string())?;
    let marked = super::claim_base::unpushed(repo, branch)? == Some(tip.id());
    let only_claim = tip.id() == start
        || (history::parents(repo, &tip).map_err(|error| error.to_string())? == [start]
            && changes_only_record(repo, &tip, task_id).map_err(|error| error.to_string())?);
    Ok(if marked && only_claim {
        EarlierClaim::Untouched(tip.id(), base)
    } else {
        EarlierClaim::Changed
    })
}

/// The branch a claim is about, as the refusal of a claimed task sees it.
struct OwnBranch<'a> {
    /// The standalone branch the claim renames, which never counts against
    /// itself.
    renamed: Option<&'a GitName>,
    /// The name of the branch the claim creates or publishes.
    branch: &'a str,
    /// What this clone holds of it. An untouched earlier claim does not
    /// count against its own repeat; any remote's branch still does.
    earlier: &'a EarlierClaim,
}

/// Refuse a claim on `task_id` that a visible branch already holds, or whose
/// work has already landed on `reference`, and return the informational
/// branches a claim reports.
fn refuse_claimed_or_landed(
    repo: &Repository,
    repo_root: &Path,
    task_id: &str,
    reference: &str,
    remotes: &BTreeSet<String>,
    own: &OwnBranch,
    target_tip: git2::Oid,
) -> Result<Vec<String>, String> {
    let ids = BTreeSet::from([task_id.to_string()]);
    let prefixes = work_prefixes(repo_root).map_err(|error| error.to_string())?;
    let mut visible = visible_work_branches(repo, &prefixes, &ids, remotes)?;
    let information = visible.information(task_id, reference);
    let mut carried = visible.claims.remove(task_id).unwrap_or_default();
    let branch = GitName::from_text(own.branch);
    if matches!(own.earlier, EarlierClaim::Untouched(..)) {
        carried.retain(|(name, _)| *name != branch);
    }
    let mut listed = Vec::new();
    for remote in remotes {
        listed.extend(remote_claims(repo, repo_root, &prefixes, task_id, remote)?);
    }
    let unpublished = listed.is_empty();
    carried.extend(listed);
    if let Some(current) = own.renamed {
        carried.retain(|(name, _)| name != current);
    }
    let (open, done) = split_landed(&carried, |tip| landed(repo, repo_root, tip, target_tip));
    if !open.is_empty() {
        let shown: Vec<String> = open.iter().map(|name| name.display().to_string()).collect();
        // Only the person can decide about such a branch. The text names no
        // push: a plain one could move a branch somebody else made meanwhile.
        let next = if matches!(own.earlier, EarlierClaim::Changed)
            && unpublished
            && open.iter().all(|name| *name == branch)
            && remotes.contains("origin")
        {
            format!(
                "; this command pushes a branch only as a failed claim left it, and this one is different; look first whether {} is on origin; if it is, stop and choose with the other person who keeps the task",
                own.branch
            )
        } else {
            String::new()
        };
        return Err(format!(
            "{task_id} is already claimed by a visible branch: {}{next}",
            shown.join(", ")
        ));
    }
    // Finished work is not claimed again (TSK-1038): the landed branch and
    // the one command that settles the record are named.
    let landed = landed_work_branches(repo, &LandLine::new(), &carried, &done, target_tip, task_id);
    if !landed.is_empty() {
        let names: Vec<String> = landed
            .iter()
            .map(|name| name.display().to_string())
            .collect();
        return Err(format!(
            "{task_id} has already landed on {} in {} while its record is still open; settle the record with `{}`",
            shown(reference),
            names.join(", "),
            landed_status_command(task_id)
        ));
    }
    Ok(information)
}

/// The exact command that repeats a claim of `task_id` on `pins`.
fn claim_command(task_id: &str, pins: &[super::work_start::ReviewedPin]) -> String {
    let pins = pins
        .iter()
        .map(|pin| format!(" --on {}@{}", pin.task_id(), pin.revision()));
    std::iter::once(format!("codeflow work claim {task_id}"))
        .chain(pins)
        .collect()
}

/// Publish the commit `tip` as `branch` to `origin`, through the hooks and
/// create-only: an existing remote branch of that name is never moved. The
/// commit is named, not the local branch, which another worktree can move
/// after `tip` was judged. Git also reports success when the remote already
/// has this commit under that name. That is somebody else's push, unless
/// `published` says that the person may have pushed the branch by hand.
/// `repeat` is the command a failure names. A published claim loses its
/// unpushed mark.
fn push_claim(
    repo_root: &Path,
    branch: &str,
    tip: git2::Oid,
    published: bool,
    repeat: &str,
) -> Result<(), String> {
    let destination = format!("refs/heads/{branch}");
    let refspec = format!("{tip}:{destination}");
    let failed = |reason: &str| {
        format!(
            "created {branch} locally; push to origin failed; once the cause is gone, run `{repeat}` to push it again: {}",
            crate::git::remote_query::display_urls(reason.trim())
        )
    };
    let out = history::command()
        .arg("-C")
        .arg(repo_root)
        .args(["push", "--porcelain"])
        .arg(format!("--force-with-lease={destination}:"))
        .arg("origin")
        .arg(&refspec)
        .output()
        .map_err(|error| failed(&error.to_string()))?;
    // One line a ref: a flag, a tab, `<from>:<to>`, a tab and the summary.
    let text = String::from_utf8_lossy(&out.stdout);
    let status = text
        .lines()
        .find(|line| line.split('\t').nth(1).is_some_and(|refs| refs == refspec));
    if out.status.success() {
        return match status.map(|line| line.as_bytes()[0]) {
            Some(b'=') if !published => Err(format!(
                "{branch} was pushed to origin by somebody else first; this claim did not take the task"
            )),
            Some(b'*' | b'=') => super::claim_base::set_unpushed(repo_root, branch, None)
                .map_err(|error| format!("{branch} is pushed to origin and claimed, but {error}")),
            _ => Err(failed("git did not report the new branch")),
        };
    }
    // `--porcelain` moves the reason of a rejected ref to standard output.
    let rejected = status.map_or(String::new(), |line| format!("{line}\n"));
    Err(failed(&format!(
        "{rejected}{}",
        String::from_utf8_lossy(&out.stderr)
    )))
}

/// Record the base of the new claim `branch`, and mark it unpushed at the
/// commit `unpushed` until its push to origin succeeds.
fn record_claim(
    repo_root: &Path,
    task_id: &str,
    branch: &str,
    declared: &str,
    base: &super::claim_base::Base,
    unpushed: Option<git2::Oid>,
) -> Result<(), String> {
    super::claim_base::record(repo_root, task_id, branch, declared, base)
        .and_then(|()| super::claim_base::set_unpushed(repo_root, branch, unpushed))
        .map_err(|error| format!("created {branch} locally; recording its base failed: {error}"))
}

/// Claim from reviewed predecessors, or rename the branch holding a new standalone record.
///
/// # Errors
/// Refuses structural readiness, an existing claim or incomparable pins before creating a branch.
pub fn claim_on(
    repo_root: &Path,
    task_id: &str,
    pins: &[super::work_start::ReviewedPin],
) -> Result<Claim, String> {
    let _own_reads = super::work_start::records_anew();
    refresh_claim(repo_root, task_id)?;
    let declared = claim_target(repo_root, task_id)?
        .ok_or_else(|| format!("{task_id} has no visible record with an integration_target"))?;
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    let has_origin = origin_available(repo.find_remote("origin"))?;
    let remotes = claim_remotes(&repo, repo_root, Some(&declared))?;
    let (reference, target_tip) = resolve_target(repo_root, &repo, &declared)?
        .ok_or_else(|| format!("target '{declared}' does not resolve here"))?;
    let stack = super::work_start::stack_base(repo_root, pins)?;
    let mut selected = super::claim_base::select(repo_root, task_id, &declared, pins)?;
    let mut tip = git2::Oid::from_str(&selected.revision).map_err(|e| e.to_string())?;
    let tree = repo
        .find_commit(if stack.is_some() { tip } else { target_tip })
        .and_then(|commit| commit.tree())
        .map_err(|error| error.to_string())?;
    let mut records = records_from_tree(&repo, &tree).map_err(|error| error.to_string())?;
    // The branch a standalone claim renames, read once with the head it
    // was judged on.
    let mut renamed = None;
    if !records.contains_key(task_id) && stack.is_none() {
        if let Some((head, task, current)) =
            standalone_claim_base(repo_root, &repo, task_id, target_tip)?
        {
            records.insert(task_id.to_string(), task);
            tip = head;
            renamed = Some(current);
        }
    }
    let reference_shown = shown(&reference);
    super::claim_base::project_dependencies(&repo, &mut records, task_id, target_tip, tip, pins)?;
    super::work_start::validate_anchored_task_on(&repo, &records, task_id, &reference, pins)
        .map_err(|error| format!("not ready on {reference_shown}: {error}"))?;
    let title = records
        .get(task_id)
        .map_or("", |record| record.title.as_str());
    let policy = crate::hooks::policy::Policy::load(repo_root)?;
    let named = super::light_paths::branch_slug(title, &policy.git.branch_name_omit_words);
    // A title edited since an earlier claim does not give it a second branch.
    let branch = super::claim_base::claimed_branch(&repo, task_id)?
        .unwrap_or_else(|| format!("task/{task_id}-{}", named.slug));
    // A standalone branch that already has its claim name was named by hand,
    // unless a claim is recorded for it.
    let same_name = renamed.as_ref() == Some(&GitName::from_text(&branch));
    // Without an origin there is no push to repeat, and a record on another
    // branch than the claimed one is not that claim.
    let earlier = if has_origin && (same_name || renamed.is_none()) {
        earlier_claim(
            &repo,
            repo_root,
            task_id,
            &branch,
            &declared,
            &selected.pins,
        )?
    } else {
        EarlierClaim::None
    };
    if same_name && !matches!(earlier, EarlierClaim::None) {
        renamed = None;
    }
    let information = refuse_claimed_or_landed(
        &repo,
        repo_root,
        task_id,
        &reference,
        &remotes,
        &OwnBranch {
            renamed: renamed.as_ref(),
            branch: &branch,
            earlier: &earlier,
        },
        target_tip,
    )?;
    if let EarlierClaim::Untouched(claimed, base) = earlier {
        tip = claimed;
        selected = base;
    } else {
        if let Some(current) = &renamed {
            require_target(&repo, tip, target_tip)?;
            rename_standalone_branch(repo_root, current, &branch, tip)?;
        } else {
            git(repo_root, &["branch", &branch, &tip.to_string()])?;
        }
        let unpushed = has_origin.then_some(tip);
        record_claim(repo_root, task_id, &branch, &declared, &selected, unpushed)?;
    }
    if has_origin {
        push_claim(
            repo_root,
            &branch,
            tip,
            same_name && renamed.is_some(),
            &claim_command(task_id, pins),
        )?;
    }
    Ok(Claim {
        branch,
        from: format!("{}@{}", shown(&selected.source), &tip.to_string()[..9]),
        pushed: has_origin,
        informational_branches: information,
        omitted_words: named.omitted,
    })
}

/// Whether the local branch `old` has `branch.<old>.*` settings in the
/// repository's git config (its remote and merge keys).
fn branch_has_tracking_config(repo_root: &Path, old: &str) -> Result<bool, String> {
    // NUL-separated, so a key is read whole whatever characters it holds.
    let keys = git_bytes(
        repo_root,
        &["config", "--local", "--name-only", "--list", "-z"],
    )?;
    let prefix = format!("branch.{old}.");
    Ok(keys
        .split(|byte| *byte == 0)
        .any(|key| key.starts_with(prefix.as_bytes())))
}

/// Rename the checked-out standalone branch `current` to `branch` at `head`.
///
/// `git branch -m` rewrites the shared git config file to move the old
/// branch's settings, which a builder seat's sandbox cannot do (TSK-1156).
/// A branch with no such settings needs no config write, so it is moved by
/// ref operations only: create the new ref, point this worktree's `HEAD` at
/// it, delete the old ref. A branch with settings keeps `git branch -m` so
/// its tracking moves with it; before it runs, the config file is probed so
/// a seat that cannot write it is refused with nothing moved, never left
/// half renamed.
fn rename_standalone_branch(
    repo_root: &Path,
    current: &crate::git::GitName,
    branch: &str,
    head: git2::Oid,
) -> Result<(), String> {
    let Ok(old) = current.rule_text() else {
        return git(repo_root, &["branch", "-m", branch]).map(drop);
    };
    if branch_has_tracking_config(repo_root, old)? {
        let (config, probe) = crate::testing::gate_guard::probe_git_config_write(repo_root);
        probe.map_err(|error| {
            format!(
                "branch {old} has tracking settings, so renaming it rewrites {}, which this process cannot write ({error}); nothing was renamed",
                crate::git::display_path(&config)
            )
        })?;
        return git(repo_root, &["branch", "-m", branch]).map(drop);
    }
    git(repo_root, &["branch", branch, &head.to_string()])?;
    let new_ref = format!("refs/heads/{branch}");
    if let Err(error) = git(repo_root, &["symbolic-ref", "HEAD", &new_ref]) {
        let _ = git(repo_root, &["update-ref", "-d", &new_ref]);
        return Err(error);
    }
    git(
        repo_root,
        &["update-ref", "-d", &format!("refs/heads/{old}")],
    )
    .map(drop)
}

/// Branches on `remote` carrying `task_id`, read from the remote itself so
/// a narrow fetch refspec cannot hide a claim. A tip this clone does not
/// have is kept as an open claim (its landing cannot be proven here).
/// `origin`'s are named by branch, another remote's as `<remote>/<branch>`,
/// as [`visible_work_branches`] names them.
fn remote_claims(
    repo: &Repository,
    repo_root: &Path,
    prefixes: &[String],
    task_id: &str,
    remote: &str,
) -> Result<Vec<(GitName, git2::Oid)>, String> {
    // OS text rule (issue 79): the advertised names are exact bytes, so a
    // name that is not valid UTF-8 stays a claim and never reads as another.
    let listed = git_bytes(repo_root, &["ls-remote", "--heads", remote])
        .map_err(|error| format!("cannot list {remote}'s branches: {error}"))?;
    let mut claims = Vec::new();
    for line in listed
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let tab = line
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| format!("{remote} advertised a malformed branch"))?;
        let sha = std::str::from_utf8(&line[..tab]).map_err(|error| error.to_string())?;
        let oid = git2::Oid::from_str(sha).map_err(|error| error.to_string())?;
        let Some(name) = GitName::from_bytes(&line[tab + 1..]).strip_prefix(b"refs/heads/") else {
            continue;
        };
        let Some(suffix) = work_suffix_name(prefixes, &name) else {
            continue;
        };
        if !suffix.starts_with(format!("{task_id}-").as_bytes()) {
            continue;
        }
        let known = repo.find_commit(oid).is_ok();
        let shown = if remote == "origin" {
            name
        } else {
            GitName::from_text(&format!("{remote}/")).joined(name.bytes())
        };
        claims.push((shown, if known { oid } else { git2::Oid::ZERO_SHA1 }));
    }
    Ok(claims)
}

/// Whether `branch` (local, or `origin/<branch>`) holds an open claim: it
/// carries a task id on a sanctioned work prefix and its tip has not landed
/// on `target` (R-27). `work next` calls such a task active, so cleanup
/// keeps its branch, even when its tip is contained in the target because
/// nothing has been committed on it yet.
pub(crate) fn is_open_claim(
    repo_root: &Path,
    repo: &Repository,
    branch: &str,
    tip: git2::Oid,
    target: git2::Oid,
) -> bool {
    let name = branch.strip_prefix("origin/").unwrap_or(branch);
    let Ok(prefixes) = work_prefixes(repo_root) else {
        return true; // cleanup refuses an unproven claim
    };
    let carries_task = work_suffix(&prefixes, name).is_some_and(|suffix| {
        let mut parts = suffix.splitn(3, '-');
        match (parts.next(), parts.next()) {
            (Some(kind), Some(number)) => {
                super::is_valid_task_format_id(&format!("{kind}-{number}"))
            }
            _ => false,
        }
    });
    carries_task && !landed(repo, repo_root, tip, target)
}

/// Other open (unlanded) visible branches carrying `task_id` than `own`: the
/// own-branch context reports them as a conflict and does not refuse (R-110).
///
/// # Errors
/// Returns the `git.claim_remotes` refusal when the policy names a remote that
/// is invalid or not configured, so the caller reports it as `work next` and
/// `work claim` do instead of listing no conflicts.
pub fn other_branches(repo_root: &Path, task_id: &str, own: &str) -> Result<Vec<String>, String> {
    let Ok(repo) = Repository::discover(repo_root) else {
        return Ok(Vec::new());
    };
    let declared = super::declared_work_target(repo_root, task_id)
        .map_err(|error| format!("cannot read task target: {error}"))?;
    let remotes = claim_remotes(&repo, repo_root, declared.as_deref())?;
    let ids = BTreeSet::from([task_id.to_string()]);
    let prefixes =
        work_prefixes(repo_root).map_err(|error| format!("cannot read work prefixes: {error}"))?;
    let carried = visible_work_branches(&repo, &prefixes, &ids, &remotes)
        .map_err(|error| format!("cannot read work branches: {error}"))?
        .claims
        .remove(task_id)
        .unwrap_or_default();
    let target_tip = declared
        .and_then(|target| resolve_target(repo_root, &repo, &target).ok().flatten())
        .map(|(_, oid)| oid);
    let open = match target_tip {
        Some(target) => split_landed(&carried, |tip| landed(&repo, repo_root, tip, target)).0,
        None => carried.into_iter().map(|(name, _)| name).collect(),
    };
    // Compared with `own` byte for byte; the answer is shown as text.
    let own = GitName::from_text(own);
    Ok(open
        .into_iter()
        .filter(|name| *name != own)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|name| name.display().to_string())
        .collect())
}

/// Other visible branches carrying `task_id` than `own`, read in process
/// only (TSK-1796): `own` is left out before anything else is looked at,
/// and no landing is judged, because only `git cherry` and `git rev-list`
/// can prove one and the read-only `work start` starts no git process. The
/// caller reports these branches as not known to be open or landed.
///
/// # Errors
/// Returns why the repository, the task target, the claim remotes or the
/// work branches cannot be read.
pub fn other_branches_unjudged(
    repo_root: &Path,
    task_id: &str,
    own: &str,
) -> Result<Vec<String>, String> {
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    let declared = super::declared_work_target(repo_root, task_id)
        .map_err(|error| format!("cannot read task target: {error}"))?;
    let remotes = claim_remotes(&repo, repo_root, declared.as_deref())?;
    let ids = BTreeSet::from([task_id.to_string()]);
    let prefixes =
        work_prefixes(repo_root).map_err(|error| format!("cannot read work prefixes: {error}"))?;
    let carried = visible_work_branches(&repo, &prefixes, &ids, &remotes)
        .map_err(|error| format!("cannot read work branches: {error}"))?
        .claims
        .remove(task_id)
        .unwrap_or_default();
    let own = GitName::from_text(own);
    Ok(carried
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| *name != own)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|name| name.display().to_string())
        .collect())
}

/// Tasks whose `awaiting_selection` the range from the merge-base of `base`
/// and `head` to `head` removes. A selection lands only by a planning pull
/// request (R-43), so CI refuses this on any other branch.
///
/// # Errors
///
/// Returns the reason when a revision or its records cannot be read.
pub fn selections_in_range(
    repo_root: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<String>, String> {
    let repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    let commit = |revision: &str| {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map_err(|error| format!("{revision}: {error}"))
    };
    let head = commit(head)?;
    let base = history::merge_base(&repo, commit(base)?.id(), head.id())
        .and_then(|oid| repo.find_commit(oid))
        .map_err(|error| error.to_string())?;
    let read = |commit: &git2::Commit<'_>| {
        commit
            .tree()
            .map_err(|error| error.to_string())
            .and_then(|tree| records_from_tree(&repo, &tree).map_err(|error| error.to_string()))
    };
    let before = read(&base)?;
    let after = read(&head)?;
    Ok(before
        .values()
        .filter(|record| record.kind == RecordKind::Task && record.awaiting_selection.is_some())
        .filter(|record| {
            after
                .get(&record.id)
                .is_some_and(|now| now.awaiting_selection.is_none())
        })
        .map(|record| record.id.clone())
        .collect())
}

/// Whether `branch` is an integration line that an open task still targets
/// (such a branch is never removable, R-44).
#[must_use]
pub fn is_live_integration_line(repo_root: &Path, branch: &str) -> bool {
    if !branch.starts_with("integration/") {
        return false;
    }
    let Ok(files) =
        crate::workgraph::layout::task_record_files(&repo_root.join("project-management"))
    else {
        return true; // cleanup must preserve a line whose task inventory is unproven
    };
    files.into_iter().any(|path| {
        // An unreadable record may be the one that keeps the line live.
        let Ok(content) = std::fs::read_to_string(&path) else {
            return true;
        };
        let Ok(record) = parse_record(&content, RecordKind::Task) else {
            return true;
        };
        !matches!(record.status.as_str(), "complete" | "cancelled")
            && record
                .integration_target
                .as_deref()
                .is_some_and(|target| canonical_target(target) == branch)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path alone, so it is tested where no such file can be created.
    #[cfg(unix)]
    #[test]
    fn a_shown_record_path_keeps_the_bytes_that_are_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::OsStr::from_bytes(b"project-management/tasks/TSK-1\xff.md");
        assert_eq!(
            shown_record_path(Path::new(path)),
            "project-management/tasks/TSK-1\\xff.md"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_task_record_whose_name_is_not_utf8_is_named_as_skipped() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        Repository::init(dir.path()).unwrap();
        let tasks = dir.path().join("project-management/tasks");
        std::fs::create_dir_all(&tasks).unwrap();
        // Some file systems and sandbox profiles cannot create the name.
        if std::fs::write(
            tasks.join(std::ffi::OsStr::from_bytes(b"TSK-1\xff.md")),
            "---\nid: TSK-1\nwork_target: integration/EPC-001-x\n---\n",
        )
        .is_err()
        {
            return;
        }
        let mut skipped = Vec::new();
        declared_targets(dir.path(), &mut skipped).unwrap();
        // Before, the record was left out without a word, so a target it
        // declares could go unread with nothing to say the list is short.
        assert_eq!(
            skipped,
            vec![SkippedRecord {
                path: "project-management/tasks/TSK-1\\xff.md".to_string(),
                at: "working tree".to_string(),
                reason: "the file name is not UTF-8, so the record is not read".to_string(),
                may_hide_target: true,
            }]
        );
    }

    #[test]
    fn r22_target_fetch_remote_refuses_malformed_local_ref() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        assert_eq!(
            target_fetch_remote(&repo, "main").unwrap(),
            Some("origin".into())
        );
        std::fs::write(repo.path().join("refs/heads/main"), "invalid object id\n").unwrap();
        assert!(target_fetch_remote(&repo, "main").is_err());
    }

    #[test]
    fn r22_origin_lookup_refuses_errors_but_keeps_missing_remote() {
        assert!(!origin_available(Err(git2::Error::new(
            git2::ErrorCode::NotFound,
            git2::ErrorClass::Config,
            "missing"
        )))
        .unwrap());
        assert!(origin_available(Err(git2::Error::new(
            git2::ErrorCode::Invalid,
            git2::ErrorClass::Config,
            "broken remote"
        )))
        .is_err());
    }

    #[test]
    fn git_stdout_preserves_framing_and_refuses_failed_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        let path = repo.path().join("config");
        let mut config = std::fs::read(&path).unwrap();
        config.extend_from_slice(b"\n[test]\nvalue = \"name\\n\"\ninvalid = \xff\n");
        std::fs::write(path, config).unwrap();
        assert_eq!(
            super::git(dir.path(), &["config", "--get", "test.value"]).unwrap(),
            "name\n"
        );
        assert!(super::git(dir.path(), &["config", "--get", "test.invalid"]).is_err());
    }

    use crate::workgraph::work_start::{AnchoredTask, WorkStartError};
    use std::fs;

    fn run(root: &Path, args: &[&str]) -> String {
        let out = history::command()
            .arg("-C")
            .arg(root)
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

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(root, &["init", "-q", "-b", "main"]);
        run(root, &["config", "user.email", "test@example.com"]);
        run(root, &["config", "user.name", "Test"]);
        for child in ["epics", "specs", "tasks"] {
            fs::create_dir_all(root.join("project-management").join(child)).unwrap();
        }
        epic(root, "EPC-001", "in_progress");
        fs::write(
            root.join("project-management/specs/SPC-001.md"),
            "---\nid: SPC-001\ntitle: contract\nstatus: approved\ncreated: 2026-09-27\n---\n",
        )
        .unwrap();
        dir
    }

    fn epic(root: &Path, id: &str, status: &str) {
        fs::write(
            root.join(format!("project-management/epics/{id}.md")),
            format!("---\nid: {id}\ntitle: outcome\nstatus: {status}\nwork_type: feat\nspecs: []\ncreated: 2026-09-27\n---\n"),
        )
        .unwrap();
    }

    /// A task on `main` in EPC-001 (or standalone when `epic` is None).
    fn task(root: &Path, id: &str, status: &str, deps: &str, extra: &str) {
        task_in(root, id, Some("EPC-001"), "main", status, deps, extra);
    }

    fn task_in(
        root: &Path,
        id: &str,
        epic: Option<&str>,
        target: &str,
        status: &str,
        deps: &str,
        extra: &str,
    ) {
        let (epic, reason) = match epic {
            Some(epic) => (epic.to_string(), "null".to_string()),
            None => ("null".to_string(), "\"a one-off fix\"".to_string()),
        };
        fs::write(
            root.join(format!("project-management/tasks/{id}.md")),
            format!(
                "---\nid: {id}\nepic_id: {epic}\nstandalone_reason: {reason}\nintegration_target: {target}\ntitle: \"work {id}\"\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: {deps}\n{extra}created: 2026-09-27\n---\n\n# {id}\n"
            ),
        )
        .unwrap();
    }

    fn commit(root: &Path, message: &str) -> String {
        run(root, &["add", "-A"]);
        run(root, &["commit", "-q", "-m", message]);
        run(root, &["rev-parse", "HEAD"])
    }

    fn verdict(root: &Path, id: &str) -> Result<AnchoredTask, WorkStartError> {
        let repo = Repository::open(root).unwrap();
        let tree = repo.head().unwrap().peel_to_tree().unwrap();
        let records = records_from_tree(&repo, &tree).unwrap();
        validate_anchored_task(&repo, &records, id, "main")
    }

    /// `work next` lists ready tasks by id number, so TSK-1000 follows
    /// TSK-999 and TSK-10000 follows TSK-1000.
    #[test]
    fn backlog_lists_tasks_by_id_number_past_three_digits() {
        let dir = repo();
        let root = dir.path();
        for id in ["TSK-10000", "TSK-1000", "TSK-999", "TSK-100"] {
            task(root, id, "todo", "[]", "");
        }
        commit(root, "tasks");
        let backlog = backlog(root).unwrap();
        let ids: Vec<&str> = backlog
            .entries
            .iter()
            .map(|entry| entry.task_id.as_str())
            .collect();
        assert_eq!(ids, ["TSK-100", "TSK-999", "TSK-1000", "TSK-10000"]);
    }

    /// TSK-1837: work runs by order and need. `work next` orders by state,
    /// then id, and reads no `created`, `priority` or `estimate`: the newest
    /// record with the lowest priority and the largest estimate still comes
    /// first when its id is the lowest.
    #[test]
    fn work_next_reads_no_date_estimate_or_priority() {
        let dir = repo();
        let root = dir.path();
        for (id, created, priority, estimate) in [
            ("TSK-001", "2030-12-31", "low", "XL"),
            ("TSK-002", "2026-01-01", "critical", "XS"),
            ("TSK-003", "2020-06-15", "high", "S"),
        ] {
            fs::write(
                root.join(format!("project-management/tasks/{id}.md")),
                format!(
                    "---\nid: {id}\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: main\ntitle: \"work {id}\"\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\npriority: {priority}\nestimate: {estimate}\ncreated: {created}\n---\n\n# {id}\n"
                ),
            )
            .unwrap();
        }
        commit(root, "tasks");
        let backlog = backlog(root).unwrap();
        let ids: Vec<&str> = backlog
            .entries
            .iter()
            .map(|entry| entry.task_id.as_str())
            .collect();
        assert_eq!(ids, ["TSK-001", "TSK-002", "TSK-003"]);
    }

    fn state(root: &Path, id: &str) -> Option<NotReady> {
        verdict(root, id).err().map(|error| error.not_ready())
    }

    #[test]
    fn the_core_holds_only_when_every_condition_holds() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "complete", "[]", "");
        task(root, "TSK-002", "todo", "[TSK-001]", "");
        task_in(root, "TSK-003", None, "main", "todo", "[]", "");
        task(root, "TSK-004", "in_progress", "[]", "");
        task(root, "TSK-005", "cancelled", "[]", "");
        task(root, "TSK-006", "blocked", "[]", "");
        task(
            root,
            "TSK-007",
            "todo",
            "[]",
            "awaiting_selection: docs/plan/choice.md\n",
        );
        task(root, "TSK-008", "todo", "[TSK-002]", "");
        task(root, "TSK-009", "todo", "[]", "");
        fs::write(
            root.join("project-management/specs/SPC-002.md"),
            "---\nid: SPC-002\ntitle: open\nstatus: draft\ncreated: 2026-09-27\n---\n",
        )
        .unwrap();
        let text = fs::read_to_string(root.join("project-management/tasks/TSK-009.md"))
            .unwrap()
            .replace("specs: []", "specs: [SPC-002]");
        fs::write(root.join("project-management/tasks/TSK-009.md"), text).unwrap();
        epic(root, "EPC-002", "complete");
        task_in(root, "TSK-010", Some("EPC-002"), "main", "todo", "[]", "");
        commit(root, "plan");

        assert!(verdict(root, "TSK-002").is_ok(), "all conditions hold");
        assert!(
            verdict(root, "TSK-003").is_ok(),
            "a standalone task with a reason"
        );
        assert!(
            verdict(root, "TSK-004").is_ok(),
            "in_progress stays readable"
        );
        assert_eq!(state(root, "TSK-001"), Some(NotReady::Closed));
        assert_eq!(state(root, "TSK-005"), Some(NotReady::Closed));
        assert_eq!(state(root, "TSK-006"), Some(NotReady::Blocked));
        assert!(matches!(
            verdict(root, "TSK-007"),
            Err(WorkStartError::AwaitingSelection { .. })
        ));
        assert_eq!(state(root, "TSK-007"), Some(NotReady::Blocked));
        assert!(matches!(
            verdict(root, "TSK-008"),
            Err(WorkStartError::DependencyIncomplete { .. })
        ));
        assert_eq!(state(root, "TSK-008"), Some(NotReady::Waiting));
        assert!(matches!(
            verdict(root, "TSK-009"),
            Err(WorkStartError::SpecNotReady { .. })
        ));
        assert_eq!(state(root, "TSK-009"), Some(NotReady::Waiting));
        assert!(matches!(
            verdict(root, "TSK-010"),
            Err(WorkStartError::EpicClosed { .. })
        ));
        assert_eq!(state(root, "TSK-010"), Some(NotReady::Blocked));
    }

    #[test]
    fn a_standalone_task_needs_its_reason() {
        let dir = repo();
        let root = dir.path();
        task_in(root, "TSK-001", None, "main", "todo", "[]", "");
        let text = fs::read_to_string(root.join("project-management/tasks/TSK-001.md"))
            .unwrap()
            .replace(
                "standalone_reason: \"a one-off fix\"",
                "standalone_reason: null",
            );
        fs::write(root.join("project-management/tasks/TSK-001.md"), text).unwrap();
        commit(root, "plan");
        assert_eq!(state(root, "TSK-001"), Some(NotReady::Invalid));
    }

    #[test]
    fn a_code_dependency_on_another_line_waits_for_the_change_here() {
        let dir = repo();
        let root = dir.path();
        let line = "integration/EPC-001-other";
        task_in(root, "TSK-001", Some("EPC-001"), line, "todo", "[]", "");
        task(root, "TSK-002", "todo", "[TSK-001]", "");
        commit(root, "plan");
        assert!(
            matches!(
                verdict(root, "TSK-002"),
                Err(WorkStartError::DependencyLineUnknown { .. })
            ),
            "an unfetched line is unknown, never satisfied"
        );
        run(root, &["switch", "-q", "-c", line]);
        task_in(root, "TSK-001", Some("EPC-001"), line, "complete", "[]", "");
        commit(root, "land TSK-001 on its line");
        run(root, &["switch", "-q", "main"]);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert!(
            matches!(error, WorkStartError::DependencyOnOtherLine { .. }),
            "{error}"
        );
        assert_eq!(error.not_ready(), NotReady::Waiting);
        run(root, &["merge", "-q", "--no-ff", "-m", "port", line]);
        assert!(verdict(root, "TSK-002").is_ok(), "merged into this base");
    }

    #[test]
    fn a_research_dependency_is_met_at_its_pin_only() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        let open = commit(root, "plan");
        task(root, "TSK-001", "complete", "[]", "");
        let done = commit(root, "findings");
        run(root, &["switch", "-q", "-c", "side"]);
        fs::write(root.join("note.md"), "side\n").unwrap();
        let side = commit(root, "side");
        run(root, &["switch", "-q", "main"]);
        let consumer = |pin: &str| {
            let dep = if pin.is_empty() {
                "[{id: TSK-001, kind: research}]".to_string()
            } else {
                format!("[{{id: TSK-001, kind: research, pin: \"{pin}\"}}]")
            };
            task(root, "TSK-002", "todo", &dep, "");
            // The same predecessor may be a code dependency of another task.
            task(root, "TSK-003", "todo", "[TSK-001]", "");
            commit(root, "consumer");
            verdict(root, "TSK-002")
        };
        assert!(matches!(
            consumer(""),
            Err(WorkStartError::DependencyUnpinned { .. })
        ));
        let error = consumer(&open).unwrap_err();
        assert!(error.to_string().contains("'todo'"), "{error}");
        let error = consumer(&side).unwrap_err();
        assert!(error.to_string().contains("not on 'main'"), "{error}");
        assert!(consumer(&done).is_ok());
        assert!(verdict(root, "TSK-003").is_ok());
    }

    /// The verdict on `id` with the records of `target`, judged for `target`.
    fn verdict_at(root: &Path, id: &str, target: &str) -> Result<AnchoredTask, WorkStartError> {
        let repo = Repository::open(root).unwrap();
        let tree = super::super::work_start::target_reference(&repo, target)
            .unwrap()
            .unwrap()
            .tree()
            .unwrap();
        let records = records_from_tree(&repo, &tree).unwrap();
        validate_anchored_task(&repo, &records, id, target)
    }

    /// TSK-381 (issue 236): the producer TSK-001 completes on its own line,
    /// the line lands on `main` and is deleted. Returns the open and
    /// completing commits and a side commit, which holds the record complete
    /// but is on no target.
    fn landed_and_deleted_producer(root: &Path) -> (String, String, String) {
        let line = "integration/EPC-002-carry";
        epic(root, "EPC-002", "in_progress");
        task_in(root, "TSK-001", Some("EPC-002"), line, "todo", "[]", "");
        let open = commit(root, "plan");
        run(root, &["switch", "-q", "-c", line]);
        task_in(root, "TSK-001", Some("EPC-002"), line, "complete", "[]", "");
        let done = commit(root, "findings");
        run(root, &["switch", "-q", "-c", "side"]);
        fs::write(root.join("note.md"), "side\n").unwrap();
        let side = commit(root, "side");
        run(root, &["switch", "-q", "main"]);
        run(root, &["merge", "-q", "--no-ff", "-m", "land", line]);
        run(root, &["branch", "-q", "-d", line]);
        (open, done, side)
    }

    /// TSK-381 AC-1 and AC-3: after the producer's line is deleted, a pin on
    /// this task's target is met; an open record at the pin, a pin on no
    /// target, a missing object and a pin before the record still refuse.
    #[test]
    fn a_research_pin_stays_met_after_its_producers_line_is_deleted() {
        let dir = repo();
        let root = dir.path();
        let before = commit(root, "scaffold");
        let (open, done, side) = landed_and_deleted_producer(root);
        pinned_consumer(root, &done);
        verdict(root, "TSK-002").expect("the pin is on this task's target");
        pinned_consumer(root, &open);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert!(
            error.to_string().contains("the record there is 'todo'"),
            "{error}"
        );
        pinned_consumer(root, &side);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "task TSK-002 pins TSK-001 at {side}: not on 'main'; \
                 'integration/EPC-002-carry' is not fetched here"
            )
        );
        assert_eq!(error.not_ready(), NotReady::Waiting);
        let missing = "0123456789abcdef0123456789abcdef01234567";
        pinned_consumer(root, missing);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not a commit in this repository"),
            "{error}"
        );
        pinned_consumer(root, &before);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert!(
            error.to_string().contains("the record is not there"),
            "{error}"
        );
    }

    /// TSK-381 AC-1 to AC-3 on a clone: the consumer's line was cut before
    /// the producer landed, the producer's line is gone, and the local `main`
    /// is behind `origin/main`. The pin is met on `origin/main`; a local
    /// `main`, behind or ahead, changes nothing, and a refusal names the
    /// refs it read.
    #[test]
    fn a_research_pin_is_read_on_origin_main_never_on_the_local_main() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-002", "todo", "[]", "");
        let cut = commit(root, "plan the consumer");
        let _origin = with_origin(root);
        let line = "integration/EPC-001-line";
        let push_line = |head: &str| {
            run(
                root,
                &[
                    "push",
                    "-q",
                    "-f",
                    "origin",
                    &format!("{head}:refs/heads/{line}"),
                ],
            );
            run(root, &["fetch", "-q", "origin"]);
        };
        push_line(&cut);
        let (_, done, side) = landed_and_deleted_producer(root);
        run(root, &["push", "-q", "origin", "main"]);
        run(root, &["switch", "-q", "--detach", &cut]);
        run(root, &["branch", "-q", "-f", "main", &cut]);
        let consumer = |pin: &str| {
            run(root, &["switch", "-q", "--detach", &cut]);
            task_in(
                root,
                "TSK-002",
                Some("EPC-001"),
                line,
                "todo",
                &format!("[{{id: TSK-001, kind: research, pin: \"{pin}\"}}]"),
                "",
            );
            push_line(&commit(root, "pin the consumer"));
            verdict_at(root, "TSK-002", &format!("origin/{line}"))
        };
        consumer(&done).expect("the pin is on origin/main");
        let error = consumer(&side).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("task TSK-002 pins TSK-001 at {side}: not on 'origin/{line}' or 'origin/main'")
        );
        run(root, &["branch", "-q", "-f", "main", &side]);
        let error = consumer(&side).unwrap_err();
        assert!(error.to_string().contains("'origin/main'"), "{error}");
    }

    /// TSK-381 AC-2, the issue comment's reproduction: the producer targets
    /// `main`, the pin is on `origin/main`, and the local `main` is behind.
    #[test]
    fn a_research_pin_on_main_is_met_while_the_local_main_is_behind() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        let behind = commit(root, "plan");
        let _origin = with_origin(root);
        task(root, "TSK-001", "complete", "[]", "");
        let done = commit(root, "findings");
        run(root, &["push", "-q", "origin", "main"]);
        run(
            root,
            &["switch", "-q", "-c", "integration/EPC-001-line", &behind],
        );
        run(root, &["branch", "-q", "-f", "main", &behind]);
        task_in(
            root,
            "TSK-002",
            Some("EPC-001"),
            "integration/EPC-001-line",
            "todo",
            &format!("[{{id: TSK-001, kind: research, pin: \"{done}\"}}]"),
            "",
        );
        commit(root, "pin the consumer");
        verdict_at(root, "TSK-002", "integration/EPC-001-line")
            .expect("the pin is on origin/main although the local main is behind");
    }

    /// TSK-381 review round 1: a clone whose `origin/main` holds TSK-001 open
    /// on `target`, and whose unpushed local `branch` completes it. TSK-002 on
    /// the local `main` pins that forged completion. Returns the origin and
    /// the pin.
    fn forged_producer(root: &Path, target: &str, branch: &str) -> (tempfile::TempDir, String) {
        task_in(root, "TSK-001", Some("EPC-001"), target, "todo", "[]", "");
        commit(root, "plan");
        let origin = with_origin(root);
        run(root, &["switch", "-q", "-c", branch]);
        task_in(
            root,
            "TSK-001",
            Some("EPC-001"),
            target,
            "complete",
            "[]",
            "",
        );
        let pin = commit(root, "forge the findings");
        run(root, &["switch", "-q", "main"]);
        pinned_consumer(root, &pin);
        (origin, pin)
    }

    /// Grok F1 demonstration 1 and SF-2: with a remote present, a local
    /// branch the author made is never a landing ref, however the producer's
    /// target spells it.
    #[test]
    fn a_local_branch_is_no_landing_while_a_remote_exists() {
        for (target, branch) in [
            ("evil", "evil"),
            ("refs/heads/evil", "evil"),
            ("integration/producer-line", "integration/producer-line"),
        ] {
            let dir = repo();
            let root = dir.path();
            let (_origin, pin) = forged_producer(root, target, branch);
            let error = verdict(root, "TSK-002").unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "task TSK-002 pins TSK-001 at {pin}: not on 'origin/main'; \
                     '{target}' is not fetched here"
                ),
                "{target}"
            );
        }
    }

    /// Grok F1 demonstration 2 and SF-1: an upstream that is a local branch,
    /// set by config (`remote = .`) or by `git branch -u`, is not honoured;
    /// the authority remote's `origin/main` is read.
    #[test]
    fn a_local_upstream_is_not_honoured() {
        let dir = repo();
        let root = dir.path();
        let (_origin, pin) = forged_producer(root, "main", "evil");
        run(root, &["merge", "-q", "evil", "-m", "take the forgery"]);
        run(root, &["branch", "-q", "-f", "evil", "main"]);
        let refused = format!("task TSK-002 pins TSK-001 at {pin}: not on 'origin/main'");
        assert_eq!(verdict(root, "TSK-002").unwrap_err().to_string(), refused);
        run(root, &["config", "branch.main.remote", "."]);
        run(root, &["config", "branch.main.merge", "refs/heads/evil"]);
        assert_eq!(verdict(root, "TSK-002").unwrap_err().to_string(), refused);
        run(root, &["branch", "-q", "side", "main"]);
        run(root, &["branch", "-q", "-u", "side", "main"]);
        assert_eq!(verdict(root, "TSK-002").unwrap_err().to_string(), refused);
        run(root, &["config", "branch.main.remote", "origin"]);
        run(root, &["config", "branch.main.merge", "refs/tags/v1"]);
        run(root, &["tag", "v1", "main"]);
        assert_eq!(verdict(root, "TSK-002").unwrap_err().to_string(), refused);
    }

    /// TSK-381 SF-4: a loose `refs/remotes/origin/MAIN` holding the forged pin
    /// is the same file as `.../main` on a case-insensitive filesystem; only
    /// the spelling git lists counts, so `origin/main` reads as unfetched.
    #[test]
    fn a_tracking_ref_listed_under_another_spelling_is_unfetched() {
        let dir = repo();
        let root = dir.path();
        let (_origin, pin) = forged_producer(root, "main", "side");
        run(root, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let remotes = root.join(".git/refs/remotes/origin");
        fs::create_dir_all(&remotes).unwrap();
        fs::write(remotes.join("MAIN"), format!("{pin}\n")).unwrap();
        assert_eq!(
            verdict(root, "TSK-002").unwrap_err().to_string(),
            format!("task TSK-002 pins TSK-001 at {pin}: 'main' is not fetched here")
        );
    }

    /// Grok F1 demonstration 3: with `origin` configured but its tracking ref
    /// deleted, the local `main` does not stand in for it.
    #[test]
    fn a_deleted_tracking_ref_leaves_the_target_unfetched() {
        let dir = repo();
        let root = dir.path();
        commit(root, "scaffold");
        let _origin = with_origin(root);
        task(root, "TSK-001", "complete", "[]", "");
        let pin = commit(root, "findings, unpushed");
        pinned_consumer(root, &pin);
        run(root, &["branch", "-q", "--unset-upstream", "main"]);
        run(root, &["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(
            verdict(root, "TSK-002").unwrap_err().to_string(),
            format!("task TSK-002 pins TSK-001 at {pin}: 'main' is not fetched here")
        );
    }

    /// TSK-381 review round 2 (SF-1R): `line`'s upstream is another branch,
    /// `task/TSK-999-forge`, of the configured remote `origin`, which holds the
    /// forged pin. Returns the pin and the verdict.
    fn upstream_on_another_branch(root: &Path, line: &str) -> (String, WorkStartError) {
        let (_origin, pin) = forged_producer(root, line, "side");
        run(root, &["push", "-q", "origin", "side:task/TSK-999-forge"]);
        run(root, &["fetch", "-q", "origin"]);
        if line == "main" {
            run(
                root,
                &["branch", "-q", "-u", "origin/task/TSK-999-forge", "main"],
            );
        } else {
            run(
                root,
                &["config", &format!("branch.{line}.remote"), "origin"],
            );
            run(
                root,
                &[
                    "config",
                    &format!("branch.{line}.merge"),
                    "refs/heads/task/TSK-999-forge",
                ],
            );
        }
        let error = verdict(root, "TSK-002").unwrap_err();
        (pin, error)
    }

    /// SF-1R with `git branch -u origin/task/TSK-999-forge main`.
    #[test]
    fn an_upstream_on_another_branch_is_not_honoured() {
        let dir = repo();
        let (pin, error) = upstream_on_another_branch(dir.path(), "main");
        assert_eq!(
            error.to_string(),
            format!("task TSK-002 pins TSK-001 at {pin}: not on 'origin/main'")
        );
    }

    /// SF-1R through the producer line's branch config alone.
    #[test]
    fn a_line_config_naming_another_branch_is_not_honoured() {
        let dir = repo();
        let line = "integration/producer-line";
        let (pin, error) = upstream_on_another_branch(dir.path(), line);
        assert_eq!(
            error.to_string(),
            format!(
                "task TSK-002 pins TSK-001 at {pin}: not on 'origin/main'; \
                 '{line}' is not fetched here"
            )
        );
    }

    /// The fork case stays: an upstream on another configured remote is the
    /// landing ref, although `origin/main` lacks the pin.
    #[test]
    fn an_upstream_on_another_configured_remote_is_the_landing_ref() {
        let dir = repo();
        let root = dir.path();
        commit(root, "scaffold");
        let _origin = with_origin(root);
        let upstream = tempfile::tempdir().unwrap();
        run(upstream.path(), &["init", "-q", "--bare"]);
        run(
            root,
            &[
                "remote",
                "add",
                "upstream",
                upstream.path().to_str().unwrap(),
            ],
        );
        task(root, "TSK-001", "complete", "[]", "");
        let pin = commit(root, "findings");
        run(root, &["push", "-q", "-u", "upstream", "main"]);
        pinned_consumer(root, &pin);
        verdict(root, "TSK-002").expect("the pin is on upstream/main");
    }

    /// Review finding on issue 79: an upstream remote whose name is not valid
    /// UTF-8 decoded to nothing, so that remote was silently left out of the
    /// refresh. The owner is an identity, so it is an error.
    #[test]
    fn an_upstream_remote_that_is_not_utf8_is_an_error_not_a_skip() {
        let dir = tempfile::tempdir().unwrap();
        let repo = crate::git::repo_with_refs(dir.path(), &[b"refs/heads/side"]);
        let config = repo.path().join("config");
        let mut text = fs::read(&config).unwrap();
        text.extend_from_slice(
            b"[branch \"side\"]\n\tremote = caf\xe9\n\tmerge = refs/heads/side\n",
        );
        fs::write(&config, text).unwrap();
        let repo = Repository::open(dir.path()).unwrap();
        let error = target_fetch_remote(&repo, "side").unwrap_err();
        assert!(error.contains("not valid UTF-8"), "{error}");
    }

    /// Review finding on issue 79: a branch whose name is not valid UTF-8 and
    /// carries a task id used to drop out of the visible claims, so the id read
    /// as free. It is read lossily and still claims the id.
    #[test]
    fn a_task_branch_that_is_not_utf8_still_claims_its_id() {
        let dir = repo();
        let root = dir.path();
        run(root, &["commit", "-q", "--allow-empty", "-m", "test: seed"]);
        let tip = run(root, &["rev-parse", "HEAD"]);
        let mut packed = b"# pack-refs with: peeled fully-peeled sorted \n".to_vec();
        packed.extend_from_slice(format!("{tip} refs/heads/task/TSK-238-").as_bytes());
        packed.extend_from_slice(b"caf\xe9\n");
        fs::write(root.join(".git").join("packed-refs"), packed).unwrap();
        let repository = Repository::open(root).unwrap();
        let ids = BTreeSet::from(["TSK-238".to_string()]);
        let carried =
            visible_work_branches(&repository, &["task/".to_string()], &ids, &BTreeSet::new())
                .unwrap()
                .claims;
        let claims = &carried["TSK-238"];
        assert_eq!(claims.len(), 1, "{carried:?}");
        assert_eq!(claims[0].0, GitName::from_bytes(b"task/TSK-238-caf\xe9"));
        // A real U+FFFD in another branch is another claim, not the same one.
        run(root, &["branch", "task/TSK-238-caf\u{fffd}"]);
        let carried =
            visible_work_branches(&repository, &["task/".to_string()], &ids, &BTreeSet::new())
                .unwrap()
                .claims;
        let names: BTreeSet<_> = carried["TSK-238"]
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        assert_eq!(
            names,
            BTreeSet::from([
                GitName::from_bytes(b"task/TSK-238-caf\xe9"),
                GitName::from_text("task/TSK-238-caf\u{fffd}")
            ])
        );
    }

    /// Land `branch` on `main` with a merge commit; `files` are what its one
    /// commit writes.
    fn land(root: &Path, branch: &str, files: &[(&str, &str)]) {
        run(root, &["switch", "-q", "-c", branch, "main"]);
        for (path, content) in files {
            // A record keeps its front matter; a note is appended.
            let path = root.join(path);
            let mut text = fs::read_to_string(&path).unwrap_or_default();
            text.push_str(content);
            fs::write(path, text).unwrap();
        }
        commit(root, "work");
        run(root, &["switch", "-q", "main"]);
        run(root, &["merge", "-q", "--no-ff", "-m", "land", branch]);
    }

    /// TSK-1038: a task whose branch landed with work, record still `todo`,
    /// is `landed` (never `ready`) and `claim` refuses it by name.
    #[test]
    fn a_task_whose_work_landed_is_landed_not_ready_and_is_not_claimed() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        commit(root, "plan");
        land(root, "task/TSK-001-done", &[("done.txt", "done\n")]);

        let backlog = backlog(root).unwrap();
        let landed = entry(&backlog, "TSK-001");
        assert_eq!(landed.state, State::Landed);
        assert_eq!(landed.landed_branches, ["task/TSK-001-done"]);
        assert_eq!(landed.landed_branch_names, ["task/TSK-001-done"]);
        assert!(landed.branches.is_empty());
        assert_eq!(entry(&backlog, "TSK-002").state, State::Ready);
        assert_eq!(
            backlog.counts_line(),
            "[ ] To do 1, ~ In progress 0, + Merged 1, - Waiting for others 0, = On hold 0, x Record error 0"
        );
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("already landed"), "{refused}");
        assert!(refused.contains("task/TSK-001-done"), "{refused}");
        assert!(
            refused.contains("codeflow task status TSK-001 complete"),
            "{refused}"
        );
        claim(root, "TSK-002").unwrap();
    }

    /// TSK-1038 AC-4: a landed branch that changed only the task's own
    /// record is not finished work, even with the line merged into it.
    #[test]
    fn a_record_only_branch_leaves_the_task_ready() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "plan");
        run(root, &["switch", "-q", "-c", "task/TSK-001-record", "main"]);
        fs::write(
            root.join("project-management/tasks/TSK-001.md"),
            "---\nid: TSK-001\nepic_id: EPC-001\nstandalone_reason: null\nintegration_target: main\ntitle: \"work TSK-001\"\nstatus: todo\nwork_type: feat\nspecs: []\ndepends_on: []\ncreated: 2026-09-27\n---\n\n# TSK-001 amended\n",
        )
        .unwrap();
        commit(root, "amend the record");
        // The line moves, and the branch merges it in before landing.
        run(root, &["switch", "-q", "main"]);
        fs::write(root.join("other.txt"), "other\n").unwrap();
        commit(root, "other");
        run(root, &["switch", "-q", "task/TSK-001-record"]);
        run(root, &["merge", "-q", "--no-ff", "-m", "line in", "main"]);
        run(root, &["switch", "-q", "main"]);
        run(
            root,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-m",
                "land",
                "task/TSK-001-record",
            ],
        );

        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Ready);
        assert_eq!(backlog.landed, ["task/TSK-001-record"], "it did land");
        claim(root, "TSK-001").unwrap();
    }

    /// Another file beside the record makes the landed branch work, and
    /// another task's record does not stand in for the task's own.
    #[test]
    fn a_landed_branch_with_any_other_path_is_work() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        commit(root, "plan");
        land(
            root,
            "task/TSK-001-both",
            &[
                ("project-management/tasks/TSK-001.md", "x\n"),
                ("code.rs", "x\n"),
            ],
        );
        land(
            root,
            "task/TSK-002-other-record",
            &[("project-management/tasks/TSK-001.md", "y\n")],
        );
        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Landed);
        assert_eq!(entry(&backlog, "TSK-002").state, State::Landed);
    }

    /// A claim, a hold or an open branch alongside a landed one keeps its own
    /// state: only a would-be-ready task becomes `landed`.
    #[test]
    fn a_landed_branch_does_not_override_an_open_claim_or_a_hold() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "blocked", "[]", "");
        commit(root, "plan");
        land(root, "task/TSK-001-first", &[("first.txt", "1\n")]);
        run(root, &["switch", "-q", "-c", "fix/TSK-001-second", "main"]);
        fs::write(root.join("second.txt"), "2\n").unwrap();
        commit(root, "second");
        run(root, &["switch", "-q", "main"]);
        land(root, "task/TSK-002-first", &[("held.txt", "1\n")]);

        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Active);
        assert!(entry(&backlog, "TSK-001").landed_branches.is_empty());
        assert_eq!(entry(&backlog, "TSK-002").state, State::Blocked);
    }

    #[test]
    fn the_backlog_derives_every_state_from_the_same_core() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "complete", "[]", "");
        task(root, "TSK-002", "todo", "[TSK-001]", "");
        task(root, "TSK-003", "todo", "[TSK-004]", "");
        task(root, "TSK-004", "todo", "[]", "");
        task(root, "TSK-005", "blocked", "[]", "");
        task_in(root, "TSK-006", None, "main", "todo", "[]", "");
        task(root, "TSK-007", "todo", "[]", "");
        commit(root, "plan");
        // A claim that has not started: the branch sits on main's tip.
        run(root, &["branch", "task/TSK-004-claimed"]);
        // Two claims on one task: a conflict, reported not refused.
        run(root, &["branch", "task/TSK-007-one"]);
        run(root, &["switch", "-q", "-c", "fix/TSK-007-two"]);
        fs::write(root.join("fix.txt"), "fix\n").unwrap();
        commit(root, "fix");
        // A landed branch of the complete task.
        run(root, &["switch", "-q", "-c", "task/TSK-001-done", "main"]);
        fs::write(root.join("done.txt"), "done\n").unwrap();
        commit(root, "done");
        run(root, &["switch", "-q", "main"]);
        run(
            root,
            &["merge", "-q", "--no-ff", "-m", "land", "task/TSK-001-done"],
        );
        // A squash landing: patch-equivalent on main, not an ancestor.
        run(root, &["switch", "-q", "-c", "fix/TSK-001-squash", "main"]);
        fs::write(root.join("squash.txt"), "squash\n").unwrap();
        let squashed = commit(root, "squash");
        run(root, &["switch", "-q", "main"]);
        // Main moves on first, so the squash is a new commit, not the tip.
        fs::write(root.join("other.txt"), "other\n").unwrap();
        commit(root, "other");
        run(root, &["cherry-pick", &squashed]);

        let backlog = backlog(root).unwrap();
        let of = |id: &str| backlog.entries.iter().find(|entry| entry.task_id == id);
        assert_eq!(of("TSK-002").unwrap().state, State::Ready);
        assert_eq!(
            of("TSK-006").unwrap().state,
            State::Ready,
            "standalone included"
        );
        assert_eq!(of("TSK-003").unwrap().state, State::Waiting);
        assert!(of("TSK-003").unwrap().reason.contains("TSK-004"));
        assert_eq!(of("TSK-004").unwrap().state, State::Active);
        assert_eq!(of("TSK-004").unwrap().branches, ["task/TSK-004-claimed"]);
        assert_eq!(of("TSK-005").unwrap().state, State::Blocked);
        assert_eq!(of("TSK-007").unwrap().state, State::Active);
        assert!(of("TSK-001").is_none(), "closed tasks are not listed");
        assert_eq!(
            backlog.conflicts.get("TSK-007").unwrap(),
            &["fix/TSK-007-two", "task/TSK-007-one"]
        );
        assert_eq!(backlog.landed, ["fix/TSK-001-squash", "task/TSK-001-done"]);
        let progress = backlog.epics.get("EPC-001").unwrap();
        assert_eq!((progress.total, progress.complete), (6, 1));
        assert_eq!(backlog.entries[0].state, State::Ready, "ready first");
        let line = backlog.snapshot_line();
        assert!(line.starts_with("snapshot: main@"), "{line}");
        assert!(line.contains("fetched never"), "{line}");
        assert_eq!(
            backlog.counts_line(),
            "[ ] To do 2, ~ In progress 2, - Waiting for others 1, = On hold 1, x Record error 0"
        );
    }

    fn with_origin(root: &Path) -> tempfile::TempDir {
        let bare = tempfile::tempdir().unwrap();
        run(bare.path(), &["init", "-q", "--bare"]);
        run(
            root,
            &["remote", "add", "origin", bare.path().to_str().unwrap()],
        );
        run(root, &["push", "-q", "-u", "origin", "main"]);
        bare
    }

    #[test]
    fn a_claim_pushes_one_advisory_branch_and_refuses_a_second() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "complete", "[]", "");
        task(root, "TSK-002", "todo", "[TSK-001]", "");
        task(root, "TSK-003", "todo", "[TSK-002]", "");
        commit(root, "plan");
        let bare = with_origin(root);

        let claimed = claim(root, "TSK-002").unwrap();
        assert_eq!(claimed.branch, "task/TSK-002-work-tsk-002");
        assert!(claimed.pushed);
        // The claim names the fetched remote tip it was cut from (TSK-1047).
        assert!(claimed.from.starts_with("origin/main@"), "{}", claimed.from);
        let remote = run(bare.path(), &["branch", "--list"]);
        assert!(remote.contains("task/TSK-002-work-tsk-002"), "{remote}");

        let second = claim(root, "TSK-002").unwrap_err();
        assert!(second.contains("already claimed"), "{second}");
        assert!(!second.to_lowercase().contains("lock"), "{second}");
        let waiting = claim(root, "TSK-003").unwrap_err();
        assert!(waiting.contains("not ready on main"), "{waiting}");
        assert!(backlog(root).unwrap().fetched_at.is_some(), "claim fetched");
        assert_eq!(
            other_branches(root, "TSK-002", "task/TSK-002-work-tsk-002").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            other_branches(root, "TSK-002", "fix/TSK-002-mine").unwrap(),
            ["task/TSK-002-work-tsk-002"]
        );
    }

    #[test]
    fn a_claim_without_origin_stays_local() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "plan");
        let claimed = claim(root, "TSK-001").unwrap();
        assert!(!claimed.pushed);
        assert!(claimed.from.starts_with("main@"));
    }

    #[test]
    fn a_selection_removed_in_the_range_is_named() {
        let dir = repo();
        let root = dir.path();
        task(
            root,
            "TSK-001",
            "blocked",
            "[]",
            "awaiting_selection: docs/plan/choice.md\n",
        );
        commit(root, "plan");
        run(root, &["switch", "-q", "-c", "task/TSK-002-x"]);
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "select");
        assert_eq!(
            selections_in_range(root, "main", "HEAD").unwrap(),
            ["TSK-001"]
        );
        assert!(selections_in_range(root, "main", "main")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn only_an_integration_line_an_open_task_targets_is_live() {
        let dir = repo();
        let root = dir.path();
        task_in(
            root,
            "TSK-001",
            Some("EPC-001"),
            "integration/EPC-001-a",
            "todo",
            "[]",
            "",
        );
        task_in(
            root,
            "TSK-002",
            Some("EPC-001"),
            "integration/EPC-001-b",
            "complete",
            "[]",
            "",
        );
        assert!(is_live_integration_line(root, "integration/EPC-001-a"));
        assert!(!is_live_integration_line(root, "integration/EPC-001-b"));
        assert!(!is_live_integration_line(root, "task/TSK-001-x"));
    }

    // Review round 1 (Codex, TSK-103): each probe pinned as a test.

    fn entry<'b>(backlog: &'b Backlog, id: &str) -> &'b Entry {
        backlog
            .entries
            .iter()
            .find(|entry| entry.task_id == id)
            .unwrap()
    }

    fn commit_dated(root: &Path, message: &str, date: &str) -> String {
        run(root, &["add", "-A"]);
        let out = history::command()
            .arg("-C")
            .arg(root)
            .args(["commit", "-q", "-m", message])
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .output()
            .unwrap();
        assert!(out.status.success());
        run(root, &["rev-parse", "HEAD"])
    }

    /// T103-1: a tag or branch named like a pin cannot redirect it. The pin
    /// is `open`'s full object id and each ref is named exactly that, so no
    /// part of the case depends on how a prefix happens to look (TSK-156
    /// review T156-2).
    #[test]
    fn a_pin_is_an_object_id_never_a_ref_name() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        let open = commit(root, "plan");
        task(root, "TSK-001", "complete", "[]", "");
        let done = commit(root, "findings");
        pinned_consumer(root, &open);
        run(root, &["tag", &open, &done]);
        run(root, &["branch", &open, &done]);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert!(error.to_string().contains("'todo'"), "{error}");
        assert_eq!(
            entry(&backlog(root).unwrap(), "TSK-002").state,
            State::Waiting
        );
    }

    /// An abbreviated pin resolves as the object it abbreviates, never as a
    /// ref of the same name. The abbreviation is the one git reports as
    /// unambiguous in this repository (`rev-parse --short=12`), so it cannot
    /// collide with another object, and it is quoted.
    #[test]
    fn an_abbreviated_pin_resolves_as_its_object_never_a_ref_name() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        let open = commit(root, "plan");
        task(root, "TSK-001", "complete", "[]", "");
        let done = commit(root, "findings");
        let short = run(root, &["rev-parse", "--short=12", &open]);
        assert!(open.starts_with(&short) && short.len() >= 12, "{short}");
        pinned_consumer(root, &short);
        run(root, &["tag", &short, &done]);
        run(root, &["branch", &short, &done]);
        let error = verdict(root, "TSK-002").unwrap_err();
        assert!(error.to_string().contains("'todo'"), "{error}");
        // The same abbreviation of the completing commit is met.
        let met = run(root, &["rev-parse", "--short=12", &done]);
        pinned_consumer(root, &met);
        assert!(verdict(root, "TSK-002").is_ok());
    }

    /// TSK-002 depends on TSK-001's research at the quoted `pin`.
    fn pinned_consumer(root: &Path, pin: &str) {
        task(
            root,
            "TSK-002",
            "todo",
            &format!("[{{id: TSK-001, kind: research, pin: \"{pin}\"}}]"),
            "",
        );
        commit(root, "consumer");
    }

    /// TSK-156 AC-3 and TSK-142 AC-4: fixed pins, never a random commit
    /// prefix. Unquoted, a digit or exponent pin YAML reads as a number
    /// leaves the graph unreadable with the quote remedy; quoted, or kept as
    /// text, each is read as an object id and judged as one.
    #[test]
    fn a_pin_is_judged_the_same_for_fixed_digit_exponent_and_letter_cases() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "complete", "[]", "");
        commit(root, "findings");
        let graph = |pin: &str| {
            task(
                root,
                "TSK-002",
                "todo",
                &format!("[{{id: TSK-001, kind: research, pin: {pin}}}]"),
                "",
            );
            commit(root, "consumer");
            let repo = Repository::open(root).unwrap();
            let tree = repo.head().unwrap().peel_to_tree().unwrap();
            records_from_tree(&repo, &tree).map(|_| ())
        };
        for pin in ["70283613", "12345678", "949894e0"] {
            let error = graph(pin).unwrap_err().to_string();
            assert!(
                error.contains("pin reads as a YAML number"),
                "{pin}: {error}"
            );
            assert!(error.contains("must be quoted"), "{pin}: {error}");
            assert!(!error.contains("not a commit id"), "{pin}: {error}");
        }
        for pin in [
            "\"70283613\"",
            "\"12345678\"",
            "\"949894e0\"",
            "\"12e45678\"",
            // Too large for a float, so YAML keeps it as text as written.
            "12e45678",
            "0123abcd",
            "\"0123abcd\"",
        ] {
            graph(pin).unwrap();
            let error = verdict(root, "TSK-002").unwrap_err().to_string();
            assert!(
                error.contains("not an object in this repository"),
                "{pin}: {error}"
            );
        }
    }

    /// T103-2: a target on another remote is read there, never from origin.
    #[test]
    fn a_declared_remote_target_is_never_read_from_origin() {
        let dir = repo();
        let root = dir.path();
        let blocked =
            "## Blocker\n\n- reason: awaiting operator\n- owner: operator\n- revisit: approved\n";
        task_in(
            root,
            "TSK-001",
            Some("EPC-001"),
            "refs/remotes/upstream/main",
            "blocked",
            "[]",
            "",
        );
        let path = root.join("project-management/tasks/TSK-001.md");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{text}\n{blocked}")).unwrap();
        commit(root, "central");
        let central = tempfile::tempdir().unwrap();
        codeflow_fixture::clone(
            Path::new("."),
            root.to_str().unwrap(),
            central.path().to_str().unwrap(),
        )
        .bare()
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .run();
        run(
            root,
            &[
                "remote",
                "add",
                "upstream",
                central.path().to_str().unwrap(),
            ],
        );
        run(root, &["fetch", "-q", "upstream"]);
        task_in(
            root,
            "TSK-001",
            Some("EPC-001"),
            "refs/remotes/upstream/main",
            "todo",
            "[]",
            "",
        );
        commit(root, "fork");
        let fork = with_origin(root);
        run(root, &["fetch", "-q", "origin"]);
        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Blocked);
        assert!(
            backlog.snapshot_line().contains("upstream/main@"),
            "{}",
            backlog.snapshot_line()
        );
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("not ready on upstream/main"), "{refused}");
        drop(fork);
    }

    /// T103-3: a visible Blocker holds a task whatever its status; one in a
    /// comment does not.
    #[test]
    fn a_visible_blocker_holds_a_todo_task() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        task(root, "TSK-003", "todo", "[]", "");
        for (id, section) in [
            (
                "TSK-001",
                "## Blocker\n\n- reason: vendor reply\n- owner: ops\n- revisit: reply\n",
            ),
            ("TSK-002", "<!--\n## Blocker\n\n- reason: example\n-->\n"),
            ("TSK-003", "## Blocker\n\n- owner: ops\n"),
        ] {
            let path = root.join(format!("project-management/tasks/{id}.md"));
            let text = fs::read_to_string(&path).unwrap();
            fs::write(&path, format!("{text}\n{section}")).unwrap();
        }
        commit(root, "plan");
        let error = verdict(root, "TSK-001").unwrap_err();
        assert!(error.to_string().contains("vendor reply"), "{error}");
        assert!(
            verdict(root, "TSK-002").is_ok(),
            "a commented Blocker is not operative"
        );
        assert_eq!(
            state(root, "TSK-003"),
            Some(NotReady::Blocked),
            "an incomplete Blocker still holds"
        );
    }

    /// AC-1: an archive is informative; origin still owns claims.
    #[test]
    fn an_archive_branch_is_information_and_does_not_refuse_a_claim() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-194", "todo", "[]", "");
        commit(root, "plan");
        let _origin = with_origin(root);
        let archive = bare_from(root, "main");
        run(archive.path(), &["branch", "task/TSK-194-old", "main"]);
        run(
            root,
            &["remote", "add", "archive", archive.path().to_str().unwrap()],
        );
        run(root, &["fetch", "-q", "archive"]);
        assert!(other_branches(root, "TSK-194", "task/TSK-194-own")
            .unwrap()
            .is_empty());
        let claimed = claim(root, "TSK-194").unwrap();
        assert!(claimed.pushed);
        assert_eq!(claimed.informational_branches, ["also on archive: task/TSK-194-old (not a claim: archive does not carry work to main)"]);
        let refused = claim(root, "TSK-194").unwrap_err();
        assert!(
            refused.contains("already claimed by a visible branch"),
            "{refused}"
        );
    }

    /// AC-3: fork targets count origin and upstream, without counting archives.
    #[test]
    fn a_fork_counts_origin_and_upstream_claims_but_not_archive() {
        let dir = repo();
        let root = dir.path();
        let (upstream, origin) = forked(root, false);
        let archive = bare_from(root, "main");
        for (remote, bare) in [
            ("origin", &origin),
            ("upstream", &upstream),
            ("archive", &archive),
        ] {
            run(bare.path(), &["branch", "task/TSK-001-working", "main"]);
            if remote == "archive" {
                run(
                    root,
                    &["remote", "add", remote, bare.path().to_str().unwrap()],
                );
            }
            run(root, &["fetch", "-q", remote]);
        }
        let view = backlog(root).unwrap();
        let task = entry(&view, "TSK-001");
        assert_eq!(task.state, State::Active);
        assert_eq!(
            task.branches,
            ["task/TSK-001-working", "upstream/task/TSK-001-working"]
        );
        assert_eq!(view.conflicts["TSK-001"], task.branches);
        assert_eq!(
            other_branches(root, "TSK-001", "task/TSK-001-own").unwrap(),
            task.branches
        );
    }

    /// AC-4: locally fetched claims and live listings read the same remotes.
    #[test]
    fn local_and_live_claim_listings_share_remote_scope() {
        let dir = repo();
        let root = dir.path();
        let (upstream, origin) = forked(root, false);
        let archive = bare_from(root, "main");
        for (remote, bare) in [
            ("origin", &origin),
            ("upstream", &upstream),
            ("archive", &archive),
        ] {
            run(bare.path(), &["branch", "task/TSK-001-working", "main"]);
            if remote == "archive" {
                run(
                    root,
                    &["remote", "add", remote, bare.path().to_str().unwrap()],
                );
            }
            run(root, &["fetch", "-q", remote]);
        }
        let view = backlog(root).unwrap();
        assert_eq!(entry(&view, "TSK-001").branches.len(), 2);
        let repo = Repository::open(root).unwrap();
        let remotes = claim_remotes(&repo, root, Some("main")).unwrap();
        assert_eq!(
            remotes,
            BTreeSet::from(["origin".to_string(), "upstream".to_string()])
        );
        let ids = BTreeSet::from(["TSK-001".to_string()]);
        let prefixes = work_prefixes(root).unwrap();
        let scanned = visible_work_branches(&repo, &prefixes, &ids, &remotes).unwrap();
        let local_names: BTreeSet<_> = scanned.claims["TSK-001"]
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let live_names: BTreeSet<_> = remotes
            .iter()
            .flat_map(|remote| {
                remote_claims(&repo, root, &prefixes, "TSK-001", remote)
                    .unwrap()
                    .into_iter()
                    .map(|(name, _)| name)
            })
            .collect();
        assert_eq!(local_names, live_names);
        drop(repo);
        for remote in ["origin", "upstream"] {
            run(
                root,
                &[
                    "update-ref",
                    "-d",
                    &format!("refs/remotes/{remote}/task/TSK-001-working"),
                ],
            );
            run(
                root,
                &[
                    "config",
                    &format!("remote.{remote}.fetch"),
                    &format!("+refs/heads/main:refs/remotes/{remote}/main"),
                ],
            );
        }
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("task/TSK-001-working"), "{refused}");
        assert!(
            refused.contains("upstream/task/TSK-001-working"),
            "{refused}"
        );
        assert!(!refused.contains("archive"), "{refused}");
        for bare in [&origin, &upstream] {
            run(bare.path(), &["branch", "-D", "task/TSK-001-working"]);
        }
        // Excluded remotes are not contacted, even when their refs remain.
        run(
            root,
            &[
                "remote",
                "set-url",
                "archive",
                "/nonexistent-TSK-249-archive",
            ],
        );
        claim(root, "TSK-001").unwrap();
    }

    fn set_claim_remotes(root: &Path, names: &[&str]) {
        fs::create_dir_all(root.join(".codeflow")).unwrap();
        let list = names
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(",");
        fs::write(
            root.join(".codeflow/policy.json"),
            format!("{{\"schema_version\":1,\"git\":{{\"claim_remotes\":[{list}]}}}}"),
        )
        .unwrap();
    }

    /// TSK-249 review: a `git.claim_remotes` name must be a configured remote,
    /// and `other_branches` reports the refusal as `work next` does.
    #[test]
    fn claim_remotes_must_name_configured_remotes() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "plan");
        let _origin = with_origin(root);
        // An in-tree bare repository that no remote names: git would read the
        // name as a path.
        fs::create_dir_all(root.join("sub")).unwrap();
        run(root, &["init", "-q", "--bare", "sub/evil"]);
        for bad in ["archive", "sub/evil"] {
            set_claim_remotes(root, &[bad]);
            let message = backlog(root).unwrap_err();
            assert!(
                message.contains(&format!("git.claim_remotes names '{bad}'"))
                    && message.contains("not a configured remote"),
                "{message}"
            );
            let refused = claim(root, "TSK-001").unwrap_err();
            assert!(refused.contains("not a configured remote"), "{refused}");
            let others = other_branches(root, "TSK-001", "task/TSK-001-own").unwrap_err();
            assert!(others.contains(&format!("'{bad}'")), "{others}");
        }
        // Control: the same name configured as a remote is accepted.
        let archive = bare_from(root, "main");
        run(
            root,
            &["remote", "add", "archive", archive.path().to_str().unwrap()],
        );
        set_claim_remotes(root, &["archive"]);
        backlog(root).unwrap();
        assert!(other_branches(root, "TSK-001", "task/TSK-001-own")
            .unwrap()
            .is_empty());
        // Control: an invalid name keeps its existing refusal.
        set_claim_remotes(root, &["-bad"]);
        assert!(backlog(root).unwrap_err().contains("invalid remote '-bad'"));
    }

    /// T103-4: a claim on origin that a narrow fetch refspec hides still
    /// counts.
    #[test]
    fn a_remote_claim_hidden_by_the_refspec_still_counts() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "plan");
        let origin = with_origin(root);
        run(
            root,
            &["push", "-q", "origin", "main:refs/heads/task/TSK-001-other"],
        );
        run(
            root,
            &[
                "config",
                "remote.origin.fetch",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        );
        run(root, &["fetch", "-q", "--prune", "origin"]);
        // Another clone pushed it: this clone never tracked it.
        run(
            root,
            &["update-ref", "-d", "refs/remotes/origin/task/TSK-001-other"],
        );
        assert!(run(root, &["branch", "-r"])
            .lines()
            .all(|line| !line.contains("TSK-001")));
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("task/TSK-001-other"), "{refused}");
        let remote = run(origin.path(), &["branch", "--list"]);
        assert!(!remote.contains("task/TSK-001-work"), "{remote}");
    }

    /// T103-5: a merge commit's own change is never proven landed by
    /// patch equivalence.
    #[test]
    fn an_unmatched_merge_is_never_proof_of_landing() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "plan");
        run(root, &["switch", "-q", "-c", "side"]);
        fs::write(root.join("side.txt"), "side\n").unwrap();
        let side = commit(root, "side");
        run(root, &["switch", "-q", "-c", "task/TSK-001-work", "main"]);
        fs::write(root.join("work.txt"), "work\n").unwrap();
        let work = commit(root, "work");
        run(root, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
        fs::write(root.join("merge-only.txt"), "only in the merge\n").unwrap();
        commit(root, "merge side");
        run(root, &["switch", "-q", "main"]);
        fs::write(root.join("other.txt"), "other\n").unwrap();
        commit(root, "other");
        // Every ordinary commit is patch-equivalent on main; the merge's own
        // file is not there.
        run(root, &["cherry-pick", &work]);
        run(root, &["cherry-pick", &side]);
        assert!(!root.join("merge-only.txt").exists());
        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Active);
        assert!(backlog.landed.is_empty(), "{:?}", backlog.landed);
    }

    /// T103-6: first-parent membership follows parent links, not dates.
    #[test]
    fn an_older_dated_child_does_not_land_a_claim() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit_dated(root, "plan", "2026-09-27T12:00:00Z");
        run(root, &["branch", "task/TSK-001-claim"]);
        fs::write(root.join("later.txt"), "later\n").unwrap();
        commit_dated(root, "child dated earlier", "2026-09-26T12:00:00Z");
        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Active);
        assert!(backlog.landed.is_empty(), "{:?}", backlog.landed);
    }

    /// T103-7: the live line is read through the record parser.
    #[test]
    fn the_live_line_is_read_through_the_record_parser() {
        let dir = repo();
        let root = dir.path();
        let line = "integration/EPC-001-live";
        task_in(root, "TSK-001", Some("EPC-001"), line, "todo", "[]", "");
        let path = root.join("project-management/tasks/TSK-001.md");
        let text = fs::read_to_string(&path).unwrap().replace(
            &format!("integration_target: {line}"),
            &format!("integration_target: '{line}'"),
        );
        fs::write(&path, format!("{text}\nAn example:\nstatus: complete\n")).unwrap();
        assert!(is_live_integration_line(root, line));
        fs::write(
            root.join("project-management/tasks/TSK-002.md"),
            "not a record",
        )
        .unwrap();
        assert!(
            is_live_integration_line(root, "integration/EPC-001-other"),
            "unreadable fails safe"
        );
    }

    /// T103-8: a Blocker outranks a claim, and the branch stays listed.
    #[test]
    fn a_blocked_task_with_a_branch_stays_blocked() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "blocked", "[]", "");
        let path = root.join("project-management/tasks/TSK-001.md");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            format!("{text}\n## Blocker\n\n- reason: vendor\n- owner: ops\n- revisit: reply\n"),
        )
        .unwrap();
        commit(root, "plan");
        run(root, &["branch", "task/TSK-001-work"]);
        let backlog = backlog(root).unwrap();
        let blocked = entry(&backlog, "TSK-001");
        assert_eq!(blocked.state, State::Blocked);
        assert_eq!(blocked.branches, ["task/TSK-001-work"]);
        assert!(blocked.reason.contains("vendor"));
        assert_eq!(backlog.in_state(State::Active).count(), 0);
    }

    const HOLD: &str =
        "\n## Blocker\n\n- reason: upstream hold\n- owner: operator\n- revisit: approved\n";

    /// TSK-001 on `main`, held by a Blocker when `held`.
    fn main_task(root: &Path, held: bool) {
        task(
            root,
            "TSK-001",
            if held { "blocked" } else { "todo" },
            "[]",
            "",
        );
        if held {
            let path = root.join("project-management/tasks/TSK-001.md");
            let text = fs::read_to_string(&path).unwrap();
            fs::write(&path, format!("{text}{HOLD}")).unwrap();
        }
    }

    fn bare_from(root: &Path, source: &str) -> tempfile::TempDir {
        let bare = tempfile::tempdir().unwrap();
        run(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
        run(
            root,
            &[
                "push",
                "-q",
                bare.path().to_str().unwrap(),
                &format!("{source}:refs/heads/main"),
            ],
        );
        bare
    }

    /// A clone whose `main` tracks `upstream/main` (TSK-001 held when
    /// `upstream_held`), with `origin` a fork one commit ahead of upstream
    /// that flips the hold. Every remote is fetched. Returns the remotes.
    fn forked(root: &Path, upstream_held: bool) -> (tempfile::TempDir, tempfile::TempDir) {
        main_task(root, upstream_held);
        commit(root, "upstream plan");
        let upstream = bare_from(root, "main");
        run(
            root,
            &[
                "remote",
                "add",
                "upstream",
                upstream.path().to_str().unwrap(),
            ],
        );
        run(root, &["fetch", "-q", "upstream"]);
        run(root, &["branch", "-q", "-u", "upstream/main", "main"]);
        run(root, &["switch", "-q", "-c", "fork", "main"]);
        main_task(root, !upstream_held);
        commit(root, "fork flips the hold");
        let origin = bare_from(root, "fork");
        run(
            root,
            &["remote", "add", "origin", origin.path().to_str().unwrap()],
        );
        run(root, &["switch", "-q", "main"]);
        run(root, &["branch", "-q", "-D", "fork"]);
        run(root, &["fetch", "-q", "origin"]);
        (upstream, origin)
    }

    /// `work start` on a fresh task branch cut from `from`, with the target
    /// resolved as the CLI resolves it.
    fn start_from(root: &Path, from: &str) -> Result<(), String> {
        run(root, &["switch", "-q", "-c", "task/TSK-001-probe", from]);
        let result = crate::workgraph::resolve_work_target_checked(root, Some("main"))
            .map_err(|error| error.to_string())
            .and_then(|resolved| {
                let target = resolved.map(|resolved| resolved.target).unwrap();
                crate::workgraph::check_work_start(root, "TSK-001", &target)
                    .map(drop)
                    .map_err(|error| error.to_string())
            });
        run(root, &["switch", "-q", "main"]);
        run(root, &["branch", "-q", "-D", "task/TSK-001-probe"]);
        result
    }

    /// R2-1: `main` tracks `upstream/main`; `origin` is a fork that removes
    /// the upstream Blocker. Next, claim and start all read `main` (the
    /// configured upstream line) and all refuse.
    #[test]
    fn a_fork_origin_never_stands_in_for_the_configured_upstream() {
        let dir = repo();
        let root = dir.path();
        let (_upstream, _origin) = forked(root, true);
        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Blocked);
        assert!(
            backlog.snapshot_line().contains(" main@"),
            "{}",
            backlog.snapshot_line()
        );
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("not ready on main"), "{refused}");
        assert!(refused.contains("upstream hold"), "{refused}");
        let started = start_from(root, "main").unwrap_err();
        assert!(started.contains("upstream hold"), "{started}");
    }

    /// R2-1, the other direction: upstream is ready and the fork adds a
    /// Blocker. All three accept, and the claim is cut from the configured
    /// upstream's fetched `main`, which it names.
    #[test]
    fn a_ready_upstream_is_ready_whatever_the_fork_says() {
        let dir = repo();
        let root = dir.path();
        let (_upstream, origin) = forked(root, false);
        let backlog = backlog(root).unwrap();
        assert_eq!(entry(&backlog, "TSK-001").state, State::Ready);
        let claimed = claim(root, "TSK-001").unwrap();
        assert!(
            claimed.from.starts_with("upstream/main@"),
            "{}",
            claimed.from
        );
        let published = run(origin.path(), &["branch", "--list"]);
        assert!(published.contains(&claimed.branch), "{published}");
        start_from(root, &claimed.branch).unwrap();
    }

    #[test]
    fn a_missing_checkout_record_uses_the_configured_upstream() {
        for held in [true, false] {
            let dir = repo();
            let root = dir.path();
            let (_upstream, _origin) = forked(root, held);
            fs::remove_file(root.join("project-management/tasks/TSK-001.md")).unwrap();
            let result = claim(root, "TSK-001");
            if held {
                let error = result.unwrap_err();
                assert!(error.contains("upstream hold"), "{error}");
            } else {
                let claim = result.unwrap();
                assert!(claim.from.starts_with("upstream/main@"), "{}", claim.from);
            }
        }
    }

    /// R2-1 controls: a local `main` ahead of its upstream is read as it is;
    /// one diverged from it is refused by all three with one reason.
    #[test]
    fn a_local_target_ahead_is_read_and_a_diverged_one_is_refused() {
        let dir = repo();
        let root = dir.path();
        let (upstream, _origin) = forked(root, true);
        main_task(root, false);
        commit(root, "local release of the hold");
        let ahead = backlog(root).unwrap();
        assert_eq!(entry(&ahead, "TSK-001").state, State::Ready);
        start_from(root, "main").unwrap();

        // Upstream moves on too: the local branch and its upstream diverge.
        let other = tempfile::tempdir().unwrap();
        codeflow_fixture::clone(
            Path::new("."),
            upstream.path().to_str().unwrap(),
            other.path().to_str().unwrap(),
        )
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .run();
        run(other.path(), &["config", "user.email", "test@example.com"]);
        run(other.path(), &["config", "user.name", "Test"]);
        fs::write(other.path().join("elsewhere.txt"), "x\n").unwrap();
        commit(other.path(), "upstream moves");
        run(other.path(), &["push", "-q", "origin", "main"]);
        run(root, &["fetch", "-q", "upstream"]);
        let diverged = backlog(root).unwrap();
        assert!(diverged
            .entries
            .iter()
            .all(|entry| entry.task_id != "TSK-001"));
        let line = diverged.snapshot_line();
        assert!(line.contains("main (local branch 'main' and"), "{line}");
        assert!(line.contains("have diverged"), "{line}");
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("have diverged"), "{refused}");
        let started = start_from(root, "main").unwrap_err();
        assert!(started.contains("have diverged"), "{started}");
    }

    /// R2-2: a claim visible on the declared target's remote counts, fetched
    /// or listed only by that remote; it is named with its remote.
    #[test]
    fn a_claim_on_the_target_remote_counts() {
        let dir = repo();
        let root = dir.path();
        task_in(
            root,
            "TSK-001",
            Some("EPC-001"),
            "refs/remotes/upstream/main",
            "todo",
            "[]",
            "",
        );
        commit(root, "plan");
        let upstream = bare_from(root, "main");
        run(
            upstream.path(),
            &["branch", "task/TSK-001-already-working", "main"],
        );
        run(
            root,
            &[
                "remote",
                "add",
                "upstream",
                upstream.path().to_str().unwrap(),
            ],
        );
        run(root, &["fetch", "-q", "upstream"]);
        let _origin = with_origin(root);

        let backlog = backlog(root).unwrap();
        let claimed = entry(&backlog, "TSK-001");
        assert_eq!(claimed.state, State::Active);
        assert_eq!(claimed.branches, ["upstream/task/TSK-001-already-working"]);
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(
            refused.contains("upstream/task/TSK-001-already-working"),
            "{refused}"
        );

        // A refspec that fetches only `main` hides it locally; listing the
        // remote still finds it.
        run(
            root,
            &[
                "config",
                "remote.upstream.fetch",
                "+refs/heads/main:refs/remotes/upstream/main",
            ],
        );
        run(
            root,
            &[
                "update-ref",
                "-d",
                "refs/remotes/upstream/task/TSK-001-already-working",
            ],
        );
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(
            refused.contains("upstream/task/TSK-001-already-working"),
            "{refused}"
        );
    }

    /// R2-3: a just-created claim is active in `work next` and retained,
    /// never removable, in the same `status` output.
    #[test]
    fn a_fresh_claim_is_active_and_never_removable() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        commit(root, "plan");
        let _origin = with_origin(root);
        let claimed = claim(root, "TSK-001").unwrap();
        let view = crate::status::collect_status(root);
        let rendered = crate::status::render_status(&view, false);
        let line = rendered
            .lines()
            .find(|line| line.contains(&claimed.branch) && line.contains("retain"))
            .unwrap_or_else(|| panic!("no cleanup line for the claim:\n{rendered:?}"));
        assert!(line.contains("retain-live"), "{line}");
        assert!(line.contains("open claim"), "{line}");
        assert!(
            !rendered
                .lines()
                .any(|line| line.contains(&claimed.branch) && line.contains("removable")),
            "{rendered:?}"
        );
        assert!(rendered.contains("In progress: TSK-001"), "{rendered:?}");
    }

    /// TSK-110 AC-2: the in-process read decides no landing by itself. On
    /// each shape it agrees with `git cherry` alone, and it spares the
    /// process only where `git cherry` could never prove a landing.
    #[test]
    fn the_in_process_landing_read_agrees_with_git_cherry() {
        let dir = repo();
        let root = dir.path();
        fs::write(root.join("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n9\n").unwrap();
        commit(root, "base");
        let branch = |name: &str, file: &str, text: &str| {
            run(root, &["switch", "-q", "-c", name, "main"]);
            fs::write(root.join(file), text).unwrap();
            commit(root, name)
        };
        // Squash-landed: the same change is on main as a new commit.
        let squashed = branch("task/TSK-001-squash", "s.txt", "s\n");
        // Rebase-landed with shifted context: the patch still matches.
        let shifted = branch(
            "task/TSK-002-shift",
            "a.txt",
            "1\n2\n3\n4\n5\n6\n7\n8\nnine\n",
        );
        // Same path, another change: a candidate `git cherry` refuses.
        branch("task/TSK-003-other", "s.txt", "other\n");
        // Never landed, and partly landed.
        branch("task/TSK-004-open", "open.txt", "open\n");
        let part = branch("task/TSK-005-part", "p1.txt", "p1\n");
        fs::write(root.join("p2.txt"), "p2\n").unwrap();
        commit(root, "part two");
        // A merge in the range, and a commit that changes nothing.
        run(root, &["switch", "-q", "-c", "task/TSK-006-merge", "main"]);
        run(
            root,
            &["merge", "-q", "--no-ff", "-m", "merge", "task/TSK-004-open"],
        );
        run(root, &["switch", "-q", "-c", "task/TSK-007-empty", "main"]);
        run(root, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        run(root, &["switch", "-q", "main"]);
        fs::write(root.join("a.txt"), "zero\n1\n2\n3\n4\n5\n6\n7\n8\n9\n").unwrap();
        commit(root, "main moves");
        run(root, &["cherry-pick", &squashed]);
        run(root, &["cherry-pick", &shifted]);
        run(root, &["cherry-pick", &part]);

        let repo = Repository::open(root).unwrap();
        let oid = |name: &str| {
            repo.revparse_single(name)
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .id()
        };
        let main = oid("main");
        for (name, landed, spared) in [
            ("task/TSK-001-squash", true, Some(true)),
            ("task/TSK-002-shift", true, Some(true)),
            ("task/TSK-003-other", false, Some(true)),
            ("task/TSK-004-open", false, Some(false)),
            ("task/TSK-005-part", false, Some(false)),
            ("task/TSK-006-merge", false, Some(false)),
            ("task/TSK-007-empty", false, None),
        ] {
            let alone = spawned_cherry_landed(root, "main", name);
            assert_eq!(alone, landed, "{name}: git cherry alone");
            assert_eq!(cherry_landed(root, "main", name), alone, "{name}");
            assert_eq!(
                could_be_patch_equivalent(&repo, main, oid(name)),
                spared,
                "{name}: in-process read"
            );
        }

        // With the digests of main's whole history the answers stay the
        // same, and a branch with a change main never made walks no range
        // of main.
        let shared = Reachable::new();
        let reachable = reachable_digests(&repo, main).expect("main's history reads");
        for (name, landed_here, spared, walks) in [
            ("task/TSK-001-squash", true, Some(true), 1),
            ("task/TSK-002-shift", true, Some(true), 1),
            ("task/TSK-003-other", false, Some(true), 1),
            ("task/TSK-004-open", false, Some(false), 0),
            ("task/TSK-005-part", false, Some(false), 0),
            ("task/TSK-006-merge", false, Some(false), 0),
            ("task/TSK-007-empty", false, None, 0),
        ] {
            UPSTREAM_WALKS.with(|count| count.set(0));
            assert_eq!(
                could_be_patch_equivalent_within(&repo, main, oid(name), Some(&reachable)),
                spared,
                "{name}: in-process read with the history digests"
            );
            assert_eq!(
                UPSTREAM_WALKS.with(std::cell::Cell::get),
                walks,
                "{name}: walks of main ^tip"
            );
            assert_eq!(
                landed_within(&repo, root, oid(name), main, Some(&shared)),
                landed_here,
                "{name}: landed with the shared digests"
            );
            assert_eq!(
                landed(&repo, root, oid(name), main),
                landed_here,
                "{name}: landed without them"
            );
        }
    }

    /// A claim decides, so it reads for itself: what a backlog has read a
    /// moment ago in the same judgment does not count. The claim parses every
    /// record again, and each of its own reads opens the blobs.
    #[test]
    fn a_claim_reads_and_parses_the_records_itself() {
        use super::super::work_start::{OPENED_BLOBS, RECORD_PARSES};
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        commit(root, "plan");
        let spec = "HEAD:project-management/tasks/TSK-002.md";
        let blob = run(root, &["rev-parse", spec]).trim().to_string();
        let object = root.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        let aside = root.join(".git/aside");

        let _judgment = history::judgment();
        assert_eq!(
            entry(&backlog_to_show(root).unwrap(), "TSK-001").state,
            State::Ready
        );
        std::fs::rename(&object, &aside).unwrap();
        let refused = claim(root, "TSK-001").unwrap_err();
        assert!(refused.contains("tasks/TSK-002.md"), "{refused}");
        std::fs::rename(&aside, &object).unwrap();

        // The claim comes straight after a backlog that has read every record.
        assert!(backlog(root).is_ok());
        OPENED_BLOBS.with(|opened| opened.borrow_mut().clear());
        RECORD_PARSES.with(|parses| parses.set(0));
        claim(root, "TSK-001").unwrap();
        let opened = OPENED_BLOBS.with(|opened| opened.borrow().clone());
        let parses = RECORD_PARSES.with(std::cell::Cell::get);
        let distinct: BTreeSet<_> = opened.iter().collect();
        assert!(distinct.len() >= 3, "two tasks and their epic");
        assert!(parses >= distinct.len(), "{parses} of {}", distinct.len());
        let blob = git2::Oid::from_str(&blob).unwrap();
        let times = opened.iter().filter(|oid| **oid == blob).count();
        assert!(times >= 2, "base selection and validation: {times}");
    }

    /// Lines cut at one tree, as one commit or as commits that differ only
    /// in metadata, are parsed once and still judged each on its own line.
    #[test]
    fn refs_on_one_tree_parse_it_once() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        for (id, line) in [
            ("TSK-002", "integration/EPC-001-a"),
            ("TSK-003", "integration/EPC-001-b"),
        ] {
            task_in(root, id, Some("EPC-001"), line, "todo", "[]", "");
        }
        commit(root, "plan");
        run(root, &["branch", "integration/EPC-001-a"]);
        run(root, &["switch", "-q", "-c", "integration/EPC-001-b"]);
        run(root, &["commit", "-q", "--allow-empty", "-m", "cut"]);
        run(root, &["switch", "-q", "main"]);

        super::super::work_start::TREE_PARSES.with(|parses| parses.set(0));
        let backlog = backlog(root).unwrap();
        let parses = super::super::work_start::TREE_PARSES.with(std::cell::Cell::get);
        assert_eq!(parses, 1, "three refs on one tree");
        let judged: Vec<(&str, &str, State)> = backlog
            .entries
            .iter()
            .map(|entry| (entry.task_id.as_str(), entry.target.as_str(), entry.state))
            .collect();
        assert_eq!(
            judged,
            [
                ("TSK-001", "main", State::Ready),
                ("TSK-002", "integration/EPC-001-a", State::Ready),
                ("TSK-003", "integration/EPC-001-b", State::Ready),
            ]
        );
        let tips: BTreeSet<_> = backlog.snapshots.iter().map(|shot| &shot.tip).collect();
        assert_eq!(tips.len(), 2, "each line keeps its own tip");
    }

    /// Renames, copies and mode changes are where changed paths could part
    /// from a patch id: the in-process read never rules out a branch
    /// `git cherry` alone finds landed, under default rename handling and
    /// with copies detected.
    #[test]
    fn the_in_process_landing_read_agrees_with_git_cherry_across_renames() {
        let dir = repo();
        let root = dir.path();
        run(root, &["config", "core.fileMode", "false"]);
        for (file, text) in [
            ("a b", "space\n"),
            ("cd", "joined\n"),
            ("dir x/f.txt", "in a dir\n"),
            ("x.txt", "plain\n"),
            ("m n", "renamed by the task\n"),
            ("c.txt", "copied\n"),
            ("run.sh", "echo run\n"),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        commit(root, "base");
        let edit = |name: &str, file: &str| {
            run(root, &["switch", "-q", "-c", name, "main"]);
            fs::write(root.join(file), format!("{name}\n")).unwrap();
            commit(root, name)
        };
        let space_removed = edit("task/TSK-011-space-removed", "a b");
        let space_added = edit("task/TSK-012-space-added", "cd");
        let dir_space = edit("task/TSK-013-dir-space", "dir x/f.txt");
        let renamed = edit("task/TSK-014-renamed", "x.txt");
        run(
            root,
            &["switch", "-q", "-c", "task/TSK-015-task-renames", "main"],
        );
        run(root, &["mv", "m n", "mn"]);
        let task_renames = commit(root, "task renames");
        run(root, &["switch", "-q", "-c", "task/TSK-016-copy", "main"]);
        fs::write(root.join("c copy.txt"), "copied\n").unwrap();
        let copy = commit(root, "copy");
        run(root, &["switch", "-q", "-c", "task/TSK-017-mode", "main"]);
        run(root, &["update-index", "--chmod=+x", "run.sh"]);
        run(root, &["commit", "-q", "-m", "mode"]);
        let mode = run(root, &["rev-parse", "HEAD"]);

        run(root, &["switch", "-q", "main"]);
        for (from, to, pick) in [
            ("a b", "ab", &space_removed),
            ("cd", "c d", &space_added),
            ("dir x", "dirx", &dir_space),
            ("x.txt", "y.txt", &renamed),
        ] {
            run(root, &["mv", from, to]);
            commit(root, &format!("rename {from}"));
            run(root, &["cherry-pick", pick]);
        }
        for pick in [&task_renames, &copy, &mode] {
            run(root, &["cherry-pick", pick]);
        }

        let repo = Repository::open(root).unwrap();
        let oid = |name: &str| {
            repo.revparse_single(name)
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .id()
        };
        let main = oid("main");
        for copies in [false, true] {
            if copies {
                run(root, &["config", "diff.renames", "copies"]);
            }
            for (name, landed) in [
                ("task/TSK-011-space-removed", true),
                ("task/TSK-012-space-added", true),
                ("task/TSK-013-dir-space", true),
                ("task/TSK-014-renamed", false),
                ("task/TSK-015-task-renames", true),
                ("task/TSK-016-copy", true),
                ("task/TSK-017-mode", true),
            ] {
                let alone = spawned_cherry_landed(root, "main", name);
                assert_eq!(alone, landed, "{name} (copies {copies}): git cherry alone");
                assert_eq!(
                    cherry_landed(root, "main", name),
                    alone,
                    "{name} (copies {copies})"
                );
                if alone {
                    assert_ne!(
                        could_be_patch_equivalent(&repo, main, oid(name)),
                        Some(false),
                        "{name} (copies {copies}): in-process read ruled out a landing"
                    );
                }
            }
        }
    }

    /// TSK-1838 AC-1: `work next` lists Ready tasks by how many open tasks wait
    /// on them directly or through others (most first, ties by id), counts work
    /// freed on another line, ignores complete and cancelled tasks, never places
    /// Blocked or Waiting tasks before Ready ones, and keeps non-Ready states in
    /// id order.
    #[test]
    fn ready_work_that_frees_the_most_waiting_work_comes_first() {
        let dir = repo();
        let root = dir.path();
        epic(root, "EPC-002", "in_progress");
        let other_line = "integration/EPC-002-other";

        // TSK-001: Ready, 0 open waiting (closed/cancelled dependents do not count).
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-010", "complete", "[TSK-001]", "");
        task(root, "TSK-011", "cancelled", "[TSK-001]", "");

        // TSK-002: Ready, 1 open task waits.
        task(root, "TSK-002", "todo", "[]", "");
        task(root, "TSK-012", "todo", "[TSK-002]", "");

        // TSK-003: Ready, 3 open tasks wait through a diamond (counted once each).
        task(root, "TSK-003", "todo", "[]", "");
        task(root, "TSK-013", "todo", "[TSK-003]", "");
        task(root, "TSK-014", "todo", "[TSK-003]", "");
        task(root, "TSK-015", "todo", "[TSK-013, TSK-014]", "");

        // TSK-004: Ready, 1 open task waits (ties with TSK-002; id order wins).
        task(root, "TSK-004", "todo", "[]", "");
        task(root, "TSK-016", "todo", "[TSK-004]", "");

        // Blocked tasks: TSK-006 has 4 open dependents, TSK-005 has 0; neither
        // precedes Ready tasks and Blocked stays in id order.
        task(root, "TSK-005", "blocked", "[]", "");
        task(root, "TSK-006", "blocked", "[]", "");
        task(root, "TSK-017", "todo", "[TSK-006]", "");
        task(root, "TSK-018", "todo", "[TSK-017]", "");
        task(root, "TSK-019", "todo", "[TSK-018]", "");
        task(root, "TSK-020", "todo", "[TSK-019]", "");

        // Cross-line: TSK-007 on EPC-002's line frees 2 open tasks on main.
        task_in(
            root,
            "TSK-007",
            Some("EPC-002"),
            other_line,
            "todo",
            "[]",
            "",
        );
        task(root, "TSK-021", "todo", "[TSK-007]", "");
        task(root, "TSK-022", "todo", "[TSK-021]", "");

        commit(root, "plan backlog");
        run(root, &["branch", other_line]);

        let view = backlog_for_next(root).unwrap();
        let ready: Vec<(&str, Option<usize>)> = view
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(
            ready,
            [
                ("TSK-003", Some(3)),
                ("TSK-007", Some(2)),
                ("TSK-002", Some(1)),
                ("TSK-004", Some(1)),
                ("TSK-001", Some(0)),
            ]
        );

        // Waiting and Blocked never come before Ready and keep their id order.
        let states: Vec<State> = view.entries.iter().map(|e| e.state).collect();
        assert!(states.windows(2).all(|pair| pair[0] <= pair[1]));

        let waiting: Vec<&str> = view
            .in_state(State::Waiting)
            .map(|e| e.task_id.as_str())
            .collect();
        assert_eq!(
            waiting,
            [
                "TSK-012", "TSK-013", "TSK-014", "TSK-015", "TSK-016", "TSK-017", "TSK-018",
                "TSK-019", "TSK-020", "TSK-021", "TSK-022",
            ]
        );

        let blocked: Vec<(&str, Option<usize>)> = view
            .in_state(State::Blocked)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(blocked, [("TSK-005", None), ("TSK-006", None)]);
    }

    /// TSK-1838 failure boundary: a dependency cycle (multi-node or self-loop)
    /// or an invalid record is skipped by the count, keeps its state, never
    /// hangs, and lets involved ready tasks fall back to id order.
    #[test]
    fn waiting_count_skips_cycles_and_invalid_records_without_hanging() {
        let dir = repo();
        let root = dir.path();

        task(root, "TSK-001", "todo", "[]", "");
        // Two-node cycle plus a downstream task that depends only on the cycle.
        task(root, "TSK-002", "todo", "[TSK-001, TSK-003]", "");
        task(root, "TSK-003", "todo", "[TSK-002]", "");
        task(root, "TSK-004", "todo", "[TSK-002]", "");
        // Self-loop that also names TSK-001.
        task(root, "TSK-005", "todo", "[TSK-001, TSK-005]", "");
        // Invalid standalone record (missing standalone_reason) naming TSK-001,
        // plus a task depending on it.
        task_in(root, "TSK-006", None, "main", "todo", "[TSK-001]", "");
        let invalid_text = fs::read_to_string(root.join("project-management/tasks/TSK-006.md"))
            .unwrap()
            .replace(
                "standalone_reason: \"a one-off fix\"",
                "standalone_reason: null",
            );
        fs::write(
            root.join("project-management/tasks/TSK-006.md"),
            invalid_text,
        )
        .unwrap();
        task(root, "TSK-007", "todo", "[TSK-006]", "");
        // Control ready tasks: TSK-008 has 1 valid dependent; TSK-010 has 0.
        task(root, "TSK-008", "todo", "[]", "");
        task(root, "TSK-009", "todo", "[TSK-008]", "");
        task(root, "TSK-010", "todo", "[]", "");
        commit(root, "cycles and invalid record");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(entry(&view, "TSK-006").state, State::Invalid);
        assert_eq!(entry(&view, "TSK-006").waiting_tasks, None);
        for cyclic in ["TSK-002", "TSK-003", "TSK-005"] {
            assert_eq!(entry(&view, cyclic).state, State::Waiting);
            assert_eq!(entry(&view, cyclic).waiting_tasks, None);
        }
        let ready: Vec<(&str, Option<usize>)> = view
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(
            ready,
            [
                ("TSK-008", Some(1)),
                ("TSK-001", Some(0)),
                ("TSK-010", Some(0)),
            ]
        );
    }

    /// Review point 1: only edges that are actually unmet under readiness
    /// (including research pins and target-relative status) contribute; a
    /// satisfied research pin or a predecessor already complete on the waiter's
    /// target adds nothing.
    #[test]
    fn satisfied_research_pin_and_target_needs_add_nothing_to_waiting_count() {
        let dir = repo();
        let root = dir.path();
        epic(root, "EPC-002", "in_progress");
        let other_line = "integration/EPC-002-other";

        task(root, "TSK-001", "complete", "[]", "");
        let done_sha = commit(root, "TSK-001 complete");

        // On other_line, TSK-001 stays complete while TSK-004 is todo; TSK-005
        // targets other_line with both dependencies, so only TSK-004 is unmet.
        run(root, &["switch", "-q", "-c", other_line]);
        task(root, "TSK-004", "todo", "[]", "");
        task_in(
            root,
            "TSK-005",
            Some("EPC-002"),
            other_line,
            "todo",
            "[TSK-001, TSK-004]",
            "",
        );
        commit(root, "other line with TSK-001 already complete");

        // On main, reopen TSK-001 to todo (Ready). TSK-002 (blocked) and
        // TSK-003 (waiting on TSK-004) hold a satisfied research pin to done_sha
        // so neither waits on TSK-001; TSK-006 has an unpinned research edge,
        // which finishing TSK-001 never meets, so it is a wait of its own and
        // no task waits on TSK-001 (outside read point 2).
        run(root, &["switch", "-q", "main"]);
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-004", "todo", "[]", "");
        let met_pin = format!("[{{id: TSK-001, kind: research, pin: \"{done_sha}\"}}]");
        let met_pin_and_open =
            format!("[{{id: TSK-001, kind: research, pin: \"{done_sha}\"}}, TSK-004]");
        task(root, "TSK-002", "blocked", &met_pin, "");
        task(root, "TSK-003", "todo", &met_pin_and_open, "");
        task(
            root,
            "TSK-006",
            "todo",
            "[{id: TSK-001, kind: research}]",
            "",
        );
        task_in(
            root,
            "TSK-005",
            Some("EPC-002"),
            other_line,
            "todo",
            "[TSK-001, TSK-004]",
            "",
        );
        commit(root, "main reopened TSK-001");

        let view = backlog_for_next(root).unwrap();
        let ready: Vec<(&str, Option<usize>)> = view
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(ready, [("TSK-004", Some(2)), ("TSK-001", Some(0))]);
    }

    /// Review point 2: an open predecessor listed before a missing record in
    /// `depends_on` must not hide that invalid record; both orders yield the
    /// same count.
    #[test]
    fn depends_on_order_does_not_hide_a_later_missing_record() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        task(root, "TSK-003", "todo", "[]", "");
        task(root, "TSK-004", "todo", "[TSK-003]", "");
        // Missing record first vs missing record after an open predecessor.
        task(root, "TSK-005", "todo", "[TSK-999, TSK-001]", "");
        task(root, "TSK-006", "todo", "[TSK-002, TSK-999]", "");
        task(root, "TSK-007", "todo", "[TSK-006]", "");
        commit(root, "missing predecessor in both orders");

        let view = backlog_for_next(root).unwrap();
        let ready: Vec<(&str, Option<usize>)> = view
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(
            ready,
            [
                ("TSK-003", Some(1)),
                ("TSK-001", Some(0)),
                ("TSK-002", Some(0)),
            ]
        );
    }

    /// Review point 3: a damaged `complete` or `cancelled` record must still
    /// appear as `State::Invalid` ("Record error"), while staying out of the
    /// waiting count; a valid closed task with an open dependency stays closed.
    #[test]
    fn damaged_complete_or_cancelled_record_stays_invalid_and_is_not_counted() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        // Damaged complete standalone task (missing standalone_reason).
        task_in(root, "TSK-002", None, "main", "complete", "[TSK-001]", "");
        let damaged_complete = fs::read_to_string(root.join("project-management/tasks/TSK-002.md"))
            .unwrap()
            .replace(
                "standalone_reason: \"a one-off fix\"",
                "standalone_reason: null",
            );
        fs::write(
            root.join("project-management/tasks/TSK-002.md"),
            damaged_complete,
        )
        .unwrap();
        // Damaged cancelled task whose missing dependency follows an open one.
        task(root, "TSK-003", "cancelled", "[TSK-001, TSK-999]", "");
        // Valid cancelled task depending on an open task: closed, not listed.
        task(root, "TSK-004", "cancelled", "[TSK-001]", "");
        commit(root, "damaged closed records");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(entry(&view, "TSK-002").state, State::Invalid);
        assert_eq!(entry(&view, "TSK-002").waiting_tasks, None);
        assert_eq!(entry(&view, "TSK-003").state, State::Invalid);
        assert_eq!(entry(&view, "TSK-003").waiting_tasks, None);
        assert!(
            !view.entries.iter().any(|e| e.task_id == "TSK-004"),
            "valid cancelled task stays out of open backlog"
        );
        assert_eq!(entry(&view, "TSK-001").waiting_tasks, Some(0));
    }

    /// Review point 4: tasks without needs and subgraphs disconnected from
    /// Ready tasks incur no walk steps, and `backlog_to_show` (used by `orient`
    /// and `status`) skips waiting counts altogether.
    #[test]
    fn waiting_count_skips_unrelated_work_and_orient_status_backlog() {
        fn make_entry(id_num: usize, state: State) -> Entry {
            Entry {
                task_id: format!("TSK-{id_num:04}"),
                title: format!("task {id_num}"),
                epic_id: Some("EPC-001".to_string()),
                target: "main".to_string(),
                state,
                reason: String::new(),
                branches: Vec::new(),
                landed_branches: Vec::new(),
                landed_branch_names: Vec::new(),
                branch_names: Vec::new(),
                informational_branches: Vec::new(),
                waiting_tasks: None,
                order: Order::default(),
            }
        }

        // 1,000 tasks with no needs: zero graph-walk steps.
        let mut isolated: Vec<Entry> = (1..=1_000).map(|n| make_entry(n, State::Ready)).collect();
        let no_needs: Vec<TaskNeeds> = (0..1_000).map(|_| TaskNeeds::Unmet(Vec::new())).collect();
        assert_eq!(apply_waiting_counts(&mut isolated, &no_needs), 0);

        // 990 isolated Ready tasks + 500 tasks behind a Blocked root + 10-task
        // chain behind 1 Ready root: only the 10-task chain is walked.
        let mut entries = Vec::new();
        let mut needs = Vec::new();
        for n in 1..=990 {
            entries.push(make_entry(n, State::Ready));
            needs.push(TaskNeeds::Unmet(Vec::new()));
        }
        entries.push(make_entry(991, State::Blocked));
        needs.push(TaskNeeds::Unmet(Vec::new()));
        for n in 992..=1_490 {
            entries.push(make_entry(n, State::Waiting));
            needs.push(TaskNeeds::Unmet(vec![format!("TSK-{:04}", n - 1)]));
        }
        entries.push(make_entry(1_491, State::Ready));
        needs.push(TaskNeeds::Unmet(Vec::new()));
        for n in 1_492..=1_500 {
            entries.push(make_entry(n, State::Waiting));
            needs.push(TaskNeeds::Unmet(vec![format!("TSK-{:04}", n - 1)]));
        }
        let steps = apply_waiting_counts(&mut entries, &needs);
        assert!(
            steps <= 80,
            "walked outside the 10-node contributing subgraph: {steps} steps"
        );
        assert_eq!(entries[1_490].waiting_tasks, Some(9));
        assert_eq!(entries[0].waiting_tasks, Some(0));
        assert_eq!(entries[990].waiting_tasks, None);

        // `backlog_to_show` (orient/status) does not compute waiting counts or
        // reorder Ready tasks; `backlog_for_next` does.
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        task(root, "TSK-003", "todo", "[TSK-002]", "");
        task(root, "TSK-004", "todo", "[TSK-003]", "");
        commit(root, "orient and status backlog");

        let shown = backlog_to_show(root).unwrap();
        let shown_ready: Vec<(&str, Option<usize>)> = shown
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(shown_ready, [("TSK-001", None), ("TSK-002", None)]);

        let next = backlog_for_next(root).unwrap();
        let next_ready: Vec<(&str, Option<usize>)> = next
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(next_ready, [("TSK-002", Some(2)), ("TSK-001", Some(0))]);
    }

    /// TSK-1838 scale check (review point 5): 1,000 invented tasks with deep
    /// diamond chains (exponential path counts), a cycle and an invalid record
    /// stay within a deterministic step budget and produce exact waiting counts
    /// and Ready ordering.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn waiting_count_stays_fast_with_one_thousand_invented_tasks() {
        fn push(
            entries: &mut Vec<Entry>,
            needs: &mut Vec<TaskNeeds>,
            state: State,
            task_needs: TaskNeeds,
        ) -> String {
            let id_num = entries.len() + 1;
            let id = format!("TSK-{id_num:04}");
            entries.push(Entry {
                task_id: id.clone(),
                title: format!("task {id_num}"),
                epic_id: Some("EPC-001".to_string()),
                target: "main".to_string(),
                state,
                reason: String::new(),
                branches: Vec::new(),
                landed_branches: Vec::new(),
                landed_branch_names: Vec::new(),
                branch_names: Vec::new(),
                informational_branches: Vec::new(),
                waiting_tasks: None,
                order: Order::default(),
            });
            needs.push(task_needs);
            id
        }

        let mut entries = Vec::with_capacity(1_000);
        let mut needs: Vec<TaskNeeds> = Vec::with_capacity(1_000);

        let root_zero = push(
            &mut entries,
            &mut needs,
            State::Ready,
            TaskNeeds::Unmet(Vec::new()),
        );
        let root_mid = push(
            &mut entries,
            &mut needs,
            State::Ready,
            TaskNeeds::Unmet(Vec::new()),
        );
        let root_top = push(
            &mut entries,
            &mut needs,
            State::Ready,
            TaskNeeds::Unmet(Vec::new()),
        );

        // 100 chained diamonds (300 waiting tasks) behind root_mid.
        let mut prev = root_mid.clone();
        for _ in 0..100 {
            let left = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![prev.clone()]),
            );
            let right = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![prev]),
            );
            prev = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![left, right]),
            );
        }

        // 200 chained diamonds (600 waiting tasks) plus an 86-task tail behind root_top.
        let mut prev = root_top.clone();
        for _ in 0..200 {
            let left = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![prev.clone()]),
            );
            let right = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![prev]),
            );
            prev = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![left, right]),
            );
        }
        for _ in 0..86 {
            prev = push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(vec![prev]),
            );
        }

        // 10-node cycle anchored at root_zero (must be skipped).
        let cycle_start = entries.len() + 1;
        for offset in 0..10 {
            let next_in_cycle = cycle_start + ((offset + 1) % 10);
            let mut task_deps = vec![format!("TSK-{next_in_cycle:04}")];
            if offset == 0 {
                task_deps.push(root_zero.clone());
            }
            push(
                &mut entries,
                &mut needs,
                State::Waiting,
                TaskNeeds::Unmet(task_deps),
            );
        }

        // 1 invalid record pointing at root_zero (must be skipped).
        let invalid_id = push(
            &mut entries,
            &mut needs,
            State::Invalid,
            TaskNeeds::Invalid("invented".into()),
        );
        assert_eq!(entries.len(), 1_000);

        let mut view = Backlog {
            entries,
            ..Backlog::default()
        };
        let steps = apply_waiting_counts(&mut view.entries, &needs);
        sort_backlog(&mut view);

        assert!(
            steps < 10_000,
            "1,000-task waiting count took {steps} steps (expected linear in subgraph size)"
        );
        let ready: Vec<(&str, Option<usize>)> = view
            .in_state(State::Ready)
            .map(|e| (e.task_id.as_str(), e.waiting_tasks))
            .collect();
        assert_eq!(
            ready,
            [
                (root_top.as_str(), Some(686)),
                (root_mid.as_str(), Some(300)),
                (root_zero.as_str(), Some(0)),
            ]
        );
        assert_eq!(entry(&view, &invalid_id).state, State::Invalid);
        assert_eq!(entry(&view, &invalid_id).waiting_tasks, None);
        for offset in 0..10 {
            let id = format!("TSK-{:04}", cycle_start + offset);
            assert_eq!(entry(&view, &id).state, State::Waiting);
            assert_eq!(entry(&view, &id).waiting_tasks, None);
        }
    }

    fn epic_placed(root: &Path, id: &str, place: &str) {
        fs::write(
            root.join(format!("project-management/epics/{id}.md")),
            format!("---\nid: {id}\ntitle: outcome\nstatus: in_progress\nwork_type: feat\nspecs: []\nplace: {place}\ncreated: 2026-09-27\n---\n"),
        )
        .unwrap();
    }

    fn mark(by: &str, at: &str) -> String {
        format!("first: {{by: {by}, reason: \"outage {by}\", at: \"{at}\"}}\n")
    }

    fn ready_order(view: &Backlog) -> Vec<&str> {
        view.in_state(State::Ready)
            .map(|e| e.task_id.as_str())
            .collect()
    }

    /// Order contract 2 and 4: a smaller place goes first; an epic without a
    /// place and a standalone task come after every placed one, equal among
    /// themselves; equal places fall to waiting work, then the number.
    #[test]
    fn ready_tasks_follow_the_feature_place_then_waiting_work_then_number() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "2");
        epic_placed(root, "EPC-002", "1");
        epic_placed(root, "EPC-003", "null");
        epic_placed(root, "EPC-004", "2");
        task_in(root, "TSK-001", Some("EPC-003"), "main", "todo", "[]", "");
        task_in(root, "TSK-002", Some("EPC-003"), "main", "todo", "[]", "");
        task_in(
            root,
            "TSK-003",
            Some("EPC-003"),
            "main",
            "todo",
            "[TSK-002]",
            "",
        );
        task_in(root, "TSK-004", None, "main", "todo", "[]", "");
        task(root, "TSK-005", "todo", "[]", "");
        task_in(root, "TSK-006", Some("EPC-004"), "main", "todo", "[]", "");
        task_in(
            root,
            "TSK-007",
            Some("EPC-004"),
            "main",
            "todo",
            "[TSK-006]",
            "",
        );
        task_in(root, "TSK-008", Some("EPC-002"), "main", "todo", "[]", "");
        commit(root, "placed features");

        let view = backlog_for_next(root).unwrap();
        // EPC-002 (1); EPC-001 and EPC-004 (2): TSK-006 has a waiter; then
        // the unplaced: TSK-002 has a waiter, then TSK-001 and TSK-004.
        assert_eq!(
            ready_order(&view),
            ["TSK-008", "TSK-006", "TSK-005", "TSK-002", "TSK-001", "TSK-004"]
        );
        assert_eq!(entry(&view, "TSK-008").order.place, Some(1));
        assert_eq!(entry(&view, "TSK-004").order.place, None);
        assert_eq!(entry(&view, "TSK-007").order.place, Some(2));
        assert!(view.first.is_none() && view.ignored_marks.is_empty());
    }

    /// Order contract, lift: a ready task an open task of an earlier feature
    /// needs, directly or through others, takes that place and names whose it
    /// is; the lift stops at work that also waits on something outside.
    #[test]
    fn an_earlier_feature_lifts_the_ready_work_it_needs_only_through_inside_waits() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "5");
        epic_placed(root, "EPC-002", "1");
        epic_placed(root, "EPC-003", "3");
        // TSK-001 (place 5) is needed by TSK-002 (5), which EPC-002's TSK-003
        // needs: lifted to 1 through TSK-002.
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[TSK-001]", "");
        task_in(
            root,
            "TSK-003",
            Some("EPC-002"),
            "main",
            "todo",
            "[TSK-002]",
            "",
        );
        // TSK-004 (5) is needed by EPC-002's TSK-005, which is blocked: no
        // lift. TSK-006 (5) is needed by EPC-002's TSK-007, which also needs a
        // spec that is not approved: no lift.
        task(root, "TSK-004", "todo", "[]", "");
        task_in(
            root,
            "TSK-005",
            Some("EPC-002"),
            "main",
            "blocked",
            "[TSK-004]",
            "",
        );
        task(root, "TSK-006", "todo", "[]", "");
        fs::write(
            root.join("project-management/specs/SPC-002.md"),
            "---\nid: SPC-002\ntitle: draft contract\nstatus: draft\ncreated: 2026-09-27\n---\n",
        )
        .unwrap();
        task_in(
            root,
            "TSK-007",
            Some("EPC-002"),
            "main",
            "todo",
            "[TSK-006]",
            "",
        );
        let spec_task = fs::read_to_string(root.join("project-management/tasks/TSK-007.md"))
            .unwrap()
            .replace("specs: []", "specs: [SPC-002]");
        fs::write(root.join("project-management/tasks/TSK-007.md"), spec_task).unwrap();
        // TSK-008 (3) stays at its own place, earlier than 5.
        task_in(root, "TSK-008", Some("EPC-003"), "main", "todo", "[]", "");
        commit(root, "lifts");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(
            ready_order(&view),
            ["TSK-001", "TSK-008", "TSK-004", "TSK-006"]
        );
        let lifted = entry(&view, "TSK-001").order.lifted.clone().unwrap();
        assert_eq!(
            (
                lifted.place,
                lifted.task_id.as_str(),
                lifted.epic_id.as_deref()
            ),
            (1, "TSK-003", Some("EPC-002"))
        );
        assert_eq!(entry(&view, "TSK-001").order.place, Some(5));
        assert_eq!(entry(&view, "TSK-004").order.lifted, None);
        assert_eq!(entry(&view, "TSK-006").order.lifted, None);
    }

    /// Order contract 1: the mark goes before every place; a marked task that
    /// waits gives the mark to the ready tasks it needs, even through blocked
    /// work, in place order among themselves; the outside wait is named.
    #[test]
    fn the_first_mark_lifts_the_ready_work_the_marked_task_needs() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "9");
        epic_placed(root, "EPC-002", "1");
        task_in(root, "TSK-001", Some("EPC-002"), "main", "todo", "[]", "");
        task(root, "TSK-002", "todo", "[]", "");
        task(root, "TSK-003", "todo", "[]", "");
        task(root, "TSK-004", "blocked", "[TSK-003]", "");
        task(
            root,
            "TSK-005",
            "todo",
            "[TSK-002, TSK-004]",
            &mark("ana", "2026-12-27T15:00:00Z"),
        );
        commit(root, "marked waiting task");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(ready_order(&view), ["TSK-003", "TSK-002", "TSK-001"]);
        let carried = entry(&view, "TSK-003").order.first.clone().unwrap();
        assert_eq!(carried.task_id, "TSK-005");
        assert_eq!(carried.mark.by, "ana");
        assert_eq!(carried.mark.reason, "outage ana");
        assert_eq!(entry(&view, "TSK-001").order.first, None);
        let first = view.first.clone().unwrap();
        assert_eq!(first.task_id, "TSK-005");
        assert_eq!(first.state, State::Waiting);
        assert_eq!(
            first
                .outside
                .iter()
                .map(|wait| wait.task_id.as_str())
                .collect::<Vec<_>>(),
            ["TSK-004"]
        );
    }

    /// Mark rules: the later `at` wins, a larger number on equal times; the
    /// others are named with why; a closed task's mark has ended and is
    /// neither followed nor named; a malformed mark is named and not followed.
    #[test]
    fn the_later_mark_wins_and_ended_or_malformed_marks_give_no_order() {
        let dir = repo();
        let root = dir.path();
        task(
            root,
            "TSK-001",
            "todo",
            "[]",
            &mark("ana", "2026-12-27T10:00:00Z"),
        );
        task(
            root,
            "TSK-002",
            "todo",
            "[]",
            &mark("bo", "2026-12-27T12:00:00Z"),
        );
        task(
            root,
            "TSK-003",
            "todo",
            "[]",
            &mark("cy", "2026-12-27T12:00:00Z"),
        );
        task(
            root,
            "TSK-004",
            "complete",
            "[]",
            &mark("di", "2026-12-28T00:00:00Z"),
        );
        task(root, "TSK-005", "todo", "[]", "first: {by: ed}\n");
        task(root, "TSK-006", "todo", "[]", "");
        commit(root, "marks");

        let view = backlog_for_next(root).unwrap();
        let first = view.first.clone().unwrap();
        assert_eq!(
            (first.task_id.as_str(), first.mark.by.as_str()),
            ("TSK-003", "cy")
        );
        assert_eq!(ready_order(&view)[0], "TSK-003");
        let ignored: Vec<(&str, &str)> = view
            .ignored_marks
            .iter()
            .map(|mark| (mark.task_id.as_str(), mark.why.as_str()))
            .collect();
        assert_eq!(ignored.len(), 3, "{ignored:?}");
        assert_eq!(ignored[0].0, "TSK-001");
        assert!(
            ignored[0].1.contains("later mark on TSK-003"),
            "{ignored:?}"
        );
        assert_eq!(ignored[1].0, "TSK-002");
        assert!(ignored[1].1.contains("same time"), "{ignored:?}");
        assert_eq!(ignored[2].0, "TSK-005");
        assert!(ignored[2].1.contains("malformed"), "{ignored:?}");
        for id in ["TSK-001", "TSK-002", "TSK-005", "TSK-006"] {
            assert_eq!(entry(&view, id).order.first, None, "{id}");
        }
    }

    /// Old records without `place` or `first` order exactly as before, and
    /// the views for `orient` and `status` read no order at all.
    #[test]
    fn records_without_order_fields_keep_the_waiting_order() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "3");
        task(
            root,
            "TSK-001",
            "todo",
            "[]",
            &mark("ana", "2026-12-27T10:00:00Z"),
        );
        task(root, "TSK-002", "todo", "[]", "");
        task(root, "TSK-003", "todo", "[TSK-002]", "");
        commit(root, "order fields present");
        let shown = backlog_to_show(root).unwrap();
        assert!(shown.first.is_none());
        assert!(shown.entries.iter().all(|e| e.order == Order::default()));
        assert_eq!(ready_order(&shown), ["TSK-001", "TSK-002"]);
    }

    /// Review point 1: a marked task whose record has an error (a need that
    /// does not exist, hidden behind an open one) or that stands in a circle
    /// does not win; its mark is named with that reason and the next valid
    /// mark counts.
    #[test]
    fn a_marked_task_with_a_record_error_or_in_a_circle_does_not_win() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-002", "todo", "[]", "");
        task(
            root,
            "TSK-001",
            "todo",
            "[TSK-002, TSK-999]",
            &mark("ana", "2026-12-27T12:00:00Z"),
        );
        task(
            root,
            "TSK-004",
            "todo",
            "[TSK-005]",
            &mark("bo", "2026-12-27T11:00:00Z"),
        );
        task(root, "TSK-005", "todo", "[TSK-004]", "");
        task(
            root,
            "TSK-006",
            "todo",
            "[]",
            &mark("cy", "2026-12-27T10:00:00Z"),
        );
        commit(root, "marks on damaged and circular tasks");

        let view = backlog_for_next(root).unwrap();
        let first = view.first.clone().unwrap();
        assert_eq!(first.task_id, "TSK-006");
        assert_eq!(ready_order(&view)[0], "TSK-006");
        let ignored: Vec<(&str, &str)> = view
            .ignored_marks
            .iter()
            .map(|mark| (mark.task_id.as_str(), mark.why.as_str()))
            .collect();
        assert_eq!(ignored.len(), 2, "{ignored:?}");
        assert_eq!(ignored[0].0, "TSK-001");
        assert!(ignored[0].1.contains("record has an error"), "{ignored:?}");
        assert!(ignored[0].1.contains("TSK-999"), "{ignored:?}");
        assert_eq!(ignored[1].0, "TSK-004");
        assert!(ignored[1].1.contains("circle"), "{ignored:?}");
    }

    /// Review point 2: a task in a circle lifts nothing. A task that needs a
    /// circle lends no place, and the mark does not pass through a circle to
    /// the ready work behind it.
    #[test]
    fn a_circle_passes_on_neither_the_place_nor_the_mark() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "5");
        epic_placed(root, "EPC-002", "1");
        task(root, "TSK-010", "todo", "[]", "");
        task_in(
            root,
            "TSK-011",
            Some("EPC-002"),
            "main",
            "todo",
            "[TSK-010, TSK-012]",
            "",
        );
        task(root, "TSK-012", "todo", "[TSK-013]", "");
        task(root, "TSK-013", "todo", "[TSK-012]", "");
        task(
            root,
            "TSK-020",
            "todo",
            "[TSK-021]",
            &mark("ana", "2026-12-27T10:00:00Z"),
        );
        task(root, "TSK-021", "todo", "[TSK-022, TSK-023]", "");
        task(root, "TSK-022", "todo", "[TSK-021]", "");
        task(root, "TSK-023", "todo", "[]", "");
        commit(root, "circles");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(entry(&view, "TSK-010").order.lifted, None);
        // Only a circle stands between TSK-020 and ready work, so no ready
        // task can carry its mark: it is named and hides nobody.
        assert!(view.first.is_none());
        let ignored = &view.ignored_marks;
        assert_eq!(ignored.len(), 1, "{ignored:?}");
        assert_eq!(ignored[0].task_id, "TSK-020");
        assert!(
            ignored[0].why.contains("no ready task can carry it"),
            "{ignored:?}"
        );
        assert_eq!(entry(&view, "TSK-023").order.first, None);
        assert_eq!(entry(&view, "TSK-010").order.first, None);
    }

    /// Review point 3: the outside wait names the need that waits on the
    /// other line, not the task's first readiness reason.
    #[test]
    fn the_outside_wait_names_the_need_on_the_other_line() {
        let dir = repo();
        let root = dir.path();
        let other_line = "integration/EPC-002-other";
        epic(root, "EPC-002", "in_progress");
        task_in(
            root,
            "TSK-031",
            Some("EPC-002"),
            other_line,
            "todo",
            "[]",
            "",
        );
        commit(root, "plan");
        run(root, &["switch", "-q", "-c", other_line]);
        task_in(
            root,
            "TSK-031",
            Some("EPC-002"),
            other_line,
            "complete",
            "[]",
            "",
        );
        commit(root, "TSK-031 complete on its line");
        run(root, &["switch", "-q", "main"]);
        task(root, "TSK-030", "todo", "[]", "");
        task(
            root,
            "TSK-032",
            "todo",
            "[TSK-030, TSK-031]",
            &mark("ana", "2026-12-27T10:00:00Z"),
        );
        commit(root, "marked task needing work on another line");

        let view = backlog_for_next(root).unwrap();
        let first = view.first.clone().unwrap();
        assert_eq!(first.task_id, "TSK-032");
        assert!(
            first.outside.iter().any(|wait| wait.task_id == "TSK-032"
                && wait.reason.contains("TSK-031")
                && wait.reason.contains(other_line)),
            "{:?}",
            first.outside
        );
        assert!(
            !first
                .outside
                .iter()
                .any(|wait| wait.reason.contains("TSK-030")),
            "{:?}",
            first.outside
        );
        assert_eq!(
            entry(&view, "TSK-030").order.first.clone().unwrap().task_id,
            "TSK-032"
        );
    }

    /// Review point 4: no place sorts after every place, whatever its number.
    #[test]
    fn no_place_sorts_after_the_largest_place() {
        let placed = |id: &str, place: Option<u64>, waiting: usize| Entry {
            task_id: id.to_string(),
            title: String::new(),
            epic_id: None,
            target: "main".to_string(),
            state: State::Ready,
            reason: String::new(),
            branches: Vec::new(),
            landed_branches: Vec::new(),
            landed_branch_names: Vec::new(),
            branch_names: Vec::new(),
            informational_branches: Vec::new(),
            waiting_tasks: Some(waiting),
            order: Order {
                place,
                ..Order::default()
            },
        };
        let mut view = Backlog {
            entries: vec![
                placed("TSK-001", None, 5),
                placed("TSK-002", Some(u64::MAX), 0),
            ],
            ..Backlog::default()
        };
        sort_backlog(&mut view);
        assert_eq!(ready_order(&view), ["TSK-002", "TSK-001"]);
    }

    /// Review point 8: the records of another line are read once per call,
    /// not once per need: 1,000 tasks that each need a different task
    /// finished on one other line, judged from real records.
    #[test]
    fn another_lines_records_are_read_once_per_call() {
        let dir = repo();
        let root = dir.path();
        let other_line = "integration/EPC-002-other";
        epic(root, "EPC-002", "in_progress");
        for n in 0..1_000 {
            task_in(
                root,
                &format!("TSK-{}", 2_000 + n),
                Some("EPC-002"),
                other_line,
                "todo",
                "[]",
                "",
            );
        }
        commit(root, "plan the line");
        run(root, &["switch", "-q", "-c", other_line]);
        for n in 0..1_000 {
            task_in(
                root,
                &format!("TSK-{}", 2_000 + n),
                Some("EPC-002"),
                other_line,
                "complete",
                "[]",
                "",
            );
        }
        commit(root, "the line finished its tasks");
        run(root, &["switch", "-q", "main"]);
        for n in 0..1_000 {
            task(
                root,
                &format!("TSK-{}", 4_000 + n),
                "todo",
                &format!("[TSK-{}]", 2_000 + n),
                "",
            );
        }
        commit(root, "work that needs the line");

        let line_tree = Repository::open(root)
            .unwrap()
            .revparse_single(other_line)
            .unwrap()
            .peel_to_tree()
            .unwrap()
            .id();
        crate::workgraph::work_start::TREE_READS.with(|reads| reads.borrow_mut().clear());
        let view = backlog_for_next(root).unwrap();
        let reads = crate::workgraph::work_start::TREE_READS.with(|reads| reads.borrow().clone());
        assert_eq!(view.in_state(State::Waiting).count(), 1_000);
        assert_eq!(reads.get(&line_tree), Some(&1), "{reads:?}");
        assert!(reads.values().all(|&count| count == 1), "{reads:?}");
    }

    /// TSK-1838: the old `priority` field gives no order. Records with it
    /// and the same records without it list ready work the same way.
    #[test]
    fn the_old_priority_field_gives_no_order() {
        let order_of = |with_priority: bool| {
            let dir = repo();
            let root = dir.path();
            for (id, priority, deps) in [
                ("TSK-001", "low", "[]"),
                ("TSK-002", "critical", "[]"),
                ("TSK-003", "high", "[]"),
                ("TSK-004", "normal", "[TSK-003]"),
            ] {
                let extra = if with_priority {
                    format!("priority: {priority}\n")
                } else {
                    String::new()
                };
                task(root, id, "todo", deps, &extra);
            }
            commit(root, "records");
            let view = backlog_for_next(root).unwrap();
            view.entries
                .iter()
                .map(|e| (e.task_id.clone(), e.state, e.waiting_tasks))
                .collect::<Vec<_>>()
        };
        let with = order_of(true);
        assert_eq!(with, order_of(false));
        let ready: Vec<&str> = with
            .iter()
            .filter(|(_, state, _)| *state == State::Ready)
            .map(|(id, _, _)| id.as_str())
            .collect();
        assert_eq!(ready, ["TSK-003", "TSK-001", "TSK-002"]);
    }

    /// Outside read point 1 (AC-1): a record that cannot be read, here one
    /// cut off before its front matter closes, ends nothing. It is left out
    /// and named with its file and reason, on the tip and in the working
    /// tree, and the rest is listed and ordered as before.
    #[test]
    fn a_cut_off_record_is_left_out_and_named_and_the_rest_is_listed() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(root, "TSK-003", "todo", "[TSK-001]", "");
        fs::write(
            root.join("project-management/tasks/TSK-002.md"),
            "---\nid: TSK-002\nepic_id: EPC-001\nstatus: to",
        )
        .unwrap();
        commit(root, "a record cut off");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(ready_order(&view), ["TSK-001"]);
        assert_eq!(entry(&view, "TSK-001").waiting_tasks, Some(1));
        assert!(!view.entries.iter().any(|e| e.task_id == "TSK-002"));
        let places: Vec<(&str, &str)> = view
            .skipped
            .iter()
            .map(|record| (record.path.as_str(), record.at.as_str()))
            .collect();
        assert_eq!(
            places,
            [
                ("project-management/tasks/TSK-002.md", "main"),
                ("project-management/tasks/TSK-002.md", "working tree"),
            ],
            "{:?}",
            view.skipped
        );
        assert!(
            view.skipped
                .iter()
                .all(|record| record.reason.contains("frontmatter")),
            "{:?}",
            view.skipped
        );
        let hides: Vec<bool> = view.skipped.iter().map(|r| r.may_hide_target).collect();
        assert_eq!(hides, [false, true]);
        // The views for orient and status leave it out the same way.
        let shown = backlog_to_show(root).unwrap();
        assert_eq!(shown.skipped.len(), 2);
        assert_eq!(
            shown.skipped_line().unwrap(),
            "left out: 2 records that cannot be read; the list may be incomplete (`codeflow work next` names them)"
        );
        assert_eq!(backlog_to_show(root).map(|b| b.skipped.len()).unwrap(), 2);
        assert_eq!(ready_order(&shown), ["TSK-001"]);
    }

    /// Outside read point 2: a research pin that fails is no need between
    /// tasks. The named task gets no count, no place and no mark from it; it
    /// is a wait of its own, named with its reason.
    #[test]
    fn a_failing_research_pin_lends_nothing_and_is_a_wait_of_its_own() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "5");
        epic_placed(root, "EPC-002", "1");
        task(root, "TSK-001", "todo", "[]", "");
        task_in(
            root,
            "TSK-002",
            Some("EPC-002"),
            "main",
            "todo",
            "[{id: TSK-001, kind: research, pin: \"1234567890123456789012345678901234567890\"}]",
            &mark("ana", "2026-12-27T10:00:00Z"),
        );
        commit(root, "a pin that cannot be met");

        let view = backlog_for_next(root).unwrap();
        let ready = entry(&view, "TSK-001");
        assert_eq!(ready.waiting_tasks, Some(0));
        assert_eq!(ready.order.lifted, None);
        assert_eq!(ready.order.first, None);
        assert!(view.first.is_none());
        let ignored = &view.ignored_marks;
        assert_eq!(ignored.len(), 1, "{ignored:?}");
        assert!(
            ignored[0].why.contains("no ready task can carry it"),
            "{ignored:?}"
        );
        assert!(
            ignored[0].why.contains("TSK-002 waits:") && ignored[0].why.contains("TSK-001"),
            "{ignored:?}"
        );
        assert_eq!(entry(&view, "TSK-002").state, State::Waiting);
    }

    /// Outside read point 3 (AC-3): a feature lends its place only through a
    /// task that can really move. When another need of the waiting task
    /// leads, also through others, to an outside hold or a circle, nothing
    /// is lent; a need that leads to ready work does not stop the lift.
    #[test]
    fn a_feature_lends_no_place_through_a_task_whose_other_need_cannot_move() {
        let dir = repo();
        let root = dir.path();
        epic_placed(root, "EPC-001", "5");
        epic_placed(root, "EPC-002", "1");
        let urgent = |root: &Path, id: &str, deps: &str| {
            task_in(root, id, Some("EPC-002"), "main", "todo", deps, "");
        };
        // TSK-002 needs TSK-001 and TSK-003; TSK-003 needs the blocked
        // TSK-004.
        task(root, "TSK-001", "todo", "[]", "");
        urgent(root, "TSK-002", "[TSK-001, TSK-003]");
        task(root, "TSK-003", "todo", "[TSK-004]", "");
        task(root, "TSK-004", "blocked", "[]", "");
        // TSK-012 needs TSK-010 and TSK-013; TSK-013 needs a circle.
        task(root, "TSK-010", "todo", "[]", "");
        urgent(root, "TSK-012", "[TSK-010, TSK-013]");
        task(root, "TSK-013", "todo", "[TSK-014]", "");
        task(root, "TSK-014", "todo", "[TSK-015]", "");
        task(root, "TSK-015", "todo", "[TSK-014]", "");
        // TSK-021 needs TSK-020 and TSK-022, which needs only ready work.
        task(root, "TSK-020", "todo", "[]", "");
        urgent(root, "TSK-021", "[TSK-020, TSK-022]");
        task(root, "TSK-022", "todo", "[TSK-023]", "");
        task(root, "TSK-023", "todo", "[]", "");
        commit(root, "lifts through tasks that can and cannot move");

        let view = backlog_for_next(root).unwrap();
        assert_eq!(entry(&view, "TSK-001").order.lifted, None);
        assert_eq!(entry(&view, "TSK-010").order.lifted, None);
        for id in ["TSK-020", "TSK-023"] {
            let lifted = entry(&view, id).order.lifted.clone().expect(id);
            assert_eq!(
                (lifted.place, lifted.task_id.as_str()),
                (1, "TSK-021"),
                "{id}"
            );
        }
        // Both at place 1; TSK-023 has two waiting tasks, TSK-020 one.
        assert_eq!(&ready_order(&view)[..2], ["TSK-023", "TSK-020"]);
    }

    /// Outside read point 5 (paper 4.2): the newest mark that some ready
    /// task can carry counts. A newer mark on a task that no ready task can
    /// carry is named as such and hides nobody; the report says what decided.
    #[test]
    fn a_newer_mark_without_a_ready_carrier_hides_no_older_mark() {
        let dir = repo();
        let root = dir.path();
        task(root, "TSK-001", "todo", "[]", "");
        task(
            root,
            "TSK-002",
            "todo",
            "[]",
            &mark("ana", "2026-12-27T10:00:00Z"),
        );
        task(
            root,
            "TSK-003",
            "blocked",
            "[]",
            &mark("bo", "2026-12-27T12:00:00Z"),
        );
        commit(root, "a newer mark on blocked work");

        let view = backlog_for_next(root).unwrap();
        let first = view.first.clone().unwrap();
        assert_eq!(first.task_id, "TSK-002");
        assert!(
            first
                .decided
                .contains("newest mark that a ready task can carry"),
            "{}",
            first.decided
        );
        assert!(
            first.decided.contains("TSK-003 has no ready task"),
            "{}",
            first.decided
        );
        assert_eq!(ready_order(&view), ["TSK-002", "TSK-001"]);
        let ignored = &view.ignored_marks;
        assert_eq!(ignored.len(), 1, "{ignored:?}");
        assert_eq!(ignored[0].task_id, "TSK-003");
        assert!(
            ignored[0].why.contains("no ready task can carry it"),
            "{ignored:?}"
        );
        assert!(ignored[0].why.contains("blocked"), "{ignored:?}");
    }

    fn marked_ready(id: &str, at: &str) -> (Entry, TaskNeeds, OrderInput) {
        let entry = Entry {
            task_id: id.to_string(),
            title: String::new(),
            epic_id: None,
            target: "main".to_string(),
            state: State::Ready,
            reason: String::new(),
            branches: Vec::new(),
            landed_branches: Vec::new(),
            landed_branch_names: Vec::new(),
            branch_names: Vec::new(),
            informational_branches: Vec::new(),
            waiting_tasks: Some(0),
            order: Order::default(),
        };
        let input = OrderInput {
            outside: Vec::new(),
            mark: Some(Ok(FirstMark {
                by: "ana".into(),
                reason: format!("outage {id}"),
                at: at.into(),
            })),
        };
        (entry, TaskNeeds::Unmet(Vec::new()), input)
    }

    /// Outside read point 4 (AC-5): on equal times the later id in the
    /// repository's own id order wins, also against an old id with two
    /// number groups, and the output names that this decided. Reading the
    /// digits of `TSK-099-999` as one number (99999) would have put it after
    /// `TSK-1000`.
    #[test]
    fn equal_times_follow_the_repository_id_order_and_say_so() {
        let at = "2026-12-27T10:00:00Z";
        let (mut entries, mut needs, mut inputs) = (Vec::new(), Vec::new(), Vec::new());
        for id in ["TSK-099-999", "TSK-1000", "TSK-999"] {
            let (entry, need, input) = marked_ready(id, at);
            entries.push(entry);
            needs.push(need);
            inputs.push(input);
        }
        let graph = NeedGraph::new(&entries, &needs);
        let circles = std::collections::HashSet::new();
        let (first, ignored, _) =
            choose_and_carry_mark(&mut entries, &needs, &inputs, &graph, &circles);
        let first = first.unwrap();
        assert_eq!(first.task_id, "TSK-1000");
        assert!(
            first.decided.contains("same time as the mark on"),
            "{}",
            first.decided
        );
        assert!(first.decided.contains("TSK-099-999"), "{}", first.decided);
        assert!(
            first
                .decided
                .contains("TSK-1000 comes later in the repository's id order"),
            "{}",
            first.decided
        );
        assert!(!first.decided.contains("newer"), "{}", first.decided);
        let ids: Vec<&str> = ignored.iter().map(|mark| mark.task_id.as_str()).collect();
        assert_eq!(ids, ["TSK-099-999", "TSK-999"]);
        assert!(
            ignored.iter().all(|mark| mark
                .why
                .contains("comes later in the repository's id order")),
            "{ignored:?}"
        );
    }

    /// Outside read, last look point 2: the explanation credits only a mark
    /// a ready task carries, and calls a mark without a carrier "newer" only
    /// when its time is later.
    #[test]
    fn the_explanation_credits_only_carried_marks_and_says_same_time_when_equal() {
        let at = "2026-12-27T10:00:00Z";
        let (mut entries, mut needs, mut inputs) = (Vec::new(), Vec::new(), Vec::new());
        for (id, state) in [
            ("TSK-001", State::Ready),
            ("TSK-002", State::Waiting),
            ("TSK-003", State::Ready),
        ] {
            let (mut entry, need, input) = marked_ready(id, at);
            entry.state = state;
            entries.push(entry);
            needs.push(need);
            inputs.push(input);
        }
        let graph = NeedGraph::new(&entries, &needs);
        let circles = std::collections::HashSet::new();
        let (first, ignored, _) =
            choose_and_carry_mark(&mut entries, &needs, &inputs, &graph, &circles);
        let first = first.unwrap();
        // TSK-003 has the latest id and a carrier; TSK-002 has none.
        assert_eq!(first.task_id, "TSK-003");
        assert!(
            first
                .decided
                .contains("the mark on TSK-001, which a ready task also carries"),
            "{}",
            first.decided
        );
        assert!(!first.decided.contains("TSK-002"), "{}", first.decided);
        assert!(!first.decided.contains("newer"), "{}", first.decided);
        let why = |id: &str| {
            ignored
                .iter()
                .find(|m| m.task_id == id)
                .unwrap()
                .why
                .clone()
        };
        assert!(why("TSK-002").contains("no ready task can carry it"));
        assert!(why("TSK-001").contains("same time"));

        // A same-time mark with a later id and no carrier is named as such,
        // never as newer.
        let (mut entries, mut needs, mut inputs) = (Vec::new(), Vec::new(), Vec::new());
        for (id, state) in [("TSK-001", State::Ready), ("TSK-002", State::Waiting)] {
            let (mut entry, need, input) = marked_ready(id, at);
            entry.state = state;
            entries.push(entry);
            needs.push(need);
            inputs.push(input);
        }
        let graph = NeedGraph::new(&entries, &needs);
        let (first, _, _) = choose_and_carry_mark(&mut entries, &needs, &inputs, &graph, &circles);
        let first = first.unwrap();
        assert_eq!(first.task_id, "TSK-001");
        assert!(!first.decided.contains("newer"), "{}", first.decided);
        assert!(
            first
                .decided
                .contains("the mark on TSK-002 has the same time but no ready task to carry it"),
            "{}",
            first.decided
        );
    }
}
