//! `codeflow board export`: read the sources and build `board/v1`.
//!
//! Three passes: `gather` reads Git, records and local test runs into one
//! `TaskInput` per task; in online mode `online::apply` adds the host's
//! answer to those inputs; `assemble` calculates every state from the inputs
//! through `state` and builds the document. So the online facts go through
//! exactly the same rules as the offline ones.
//!
//! Offline, nothing here starts a network or host process. The export
//! writes nothing to the repository.
//!
//! Lines marked `CHECK:` name an existing API whose exact signature is
//! confirmed when the draft moves into place and compiles.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use git2::{BranchType, Oid, Repository};

use super::doc::{
    self, Approval, ApprovedBy, Board, BranchHead, Counts, DamagedRecord, EpicView, Fact, MainRef,
    Mode, OnMainValue, Repository as RepoStamp, Source, TaskFactsView, TaskView, TestKind,
    TestResult, TestRun, Visibility, YesNo,
};
use super::merge::{self, Lookup, MergeIndex};
use super::model::{Calculated, Reason, ReasonKey, State};
use super::state::{self, Facts, FullTest, RecordStatus, TaskFacts};

/// What the caller asks for.
#[derive(Debug, Clone)]
pub struct Options {
    pub offline: bool,
    /// RFC 3339; offline default is the committer time of the commit read.
    pub as_of: Option<String>,
    /// The binary's version and source commit. The CLI supplies them
    /// (`CARGO_PKG_VERSION` and `CODEFLOW_SOURCE_REVISION` are set in
    /// `codeflow-cli`'s build, not in this crate).
    pub codeflow_version: String,
    pub codeflow_source: String,
    /// The home folder whose `gate-runs/` holds local full runs. The CLI
    /// passes `registry::codeflow_home()`; tests pass a temporary folder,
    /// so no test changes the process environment.
    pub home: Option<PathBuf>,
    /// `--at`: describe this commit of `main` instead of the checkout. It
    /// must be on the first-parent history of the `main` read here; the
    /// records and `main` are read at it, never from the working tree.
    pub at: Option<String>,
}

pub(super) fn reason(key: ReasonKey, detail: impl Into<String>) -> Reason {
    Reason {
        key,
        detail: detail.into(),
    }
}

pub(super) fn missing<T>(
    key: ReasonKey,
    detail: impl Into<String>,
    source: Option<&str>,
    vis: Option<Visibility>,
) -> Fact<T> {
    Fact {
        value: None,
        source: source.map(str::to_string),
        visibility: vis,
        missing: Some(reason(key, detail)),
    }
}

/// A fact this version does not read yet (TSK-1792 adds its source).
fn not_supported<T>() -> Fact<T> {
    missing(
        ReasonKey::NotSupportedByVersion,
        "not supported by this version",
        None,
        None,
    )
}

/// A host fact left unread by `--offline`.
fn offline_host<T>() -> Fact<T> {
    missing(
        ReasonKey::HostNotRead,
        "host not read: --offline",
        Some("host"),
        Some(Visibility::Host),
    )
}

pub(super) fn known<T>(value: T, source: &str, vis: Visibility) -> Fact<T> {
    Fact {
        value: Some(value),
        source: Some(source.to_string()),
        visibility: Some(vis),
        missing: None,
    }
}

pub(super) fn secs(seconds: i64) -> String {
    crate::registry::rfc3339_from_epoch_secs(u64::try_from(seconds).unwrap_or_default())
}

/// The ref `main` is read from: the remote-tracking ref when it exists,
/// else the local branch. Its last fetch time comes from the ref's reflog,
/// which is in the repository, so it does not move between two reads.
fn main_ref(repo: &Repository) -> Option<(String, Oid, Option<String>)> {
    for name in ["refs/remotes/origin/main", "refs/heads/main"] {
        if let Ok(reference) = repo.find_reference(name) {
            let oid = reference.peel_to_commit().ok()?.id();
            let fetched = repo
                .reflog(name)
                .ok()
                .and_then(|log| log.get(0).map(|entry| entry.committer().when().seconds()))
                .map(secs);
            return Some((name.to_string(), oid, fetched));
        }
    }
    None
}

/// The commit `text` names, when it is on the first-parent history of
/// `main` (`name` at `tip`). A commit that only a merged branch brought in,
/// a commit outside `main`, or a history cut by a shallow boundary is
/// refused, each with its reason.
fn named_commit_of_main(
    repo: &Repository,
    text: &str,
    name: &str,
    tip: Oid,
) -> Result<Oid, String> {
    let commit = repo
        .revparse_single(text)
        .and_then(|object| object.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|e| format!("--at {text}: no commit by that name here: {}", e.message()))?;
    let refuse = |e: git2::Error| {
        format!(
            "--at {text}: the history of {name} cannot be read: {}",
            e.message()
        )
    };
    let mut walk = crate::workgraph::history::revwalk(repo).map_err(refuse)?;
    walk.push(tip).map_err(refuse)?;
    walk.simplify_first_parent().map_err(refuse)?;
    for next in walk {
        if next.map_err(refuse)? == commit {
            return Ok(commit);
        }
    }
    Err(format!(
        "--at {text}: {commit} is not a commit of {name}; the first-parent history of {name} at {tip} was read in full and does not hold it"
    ))
}

/// The task and epic record files in the tree of `commit`, as
/// `(relative path, text)`, by the same layout as
/// `workgraph::layout::task_record_files` and `epic_record_files`: flat
/// `tasks/*.md` and `epics/*.md`, and the legacy `epics/<id>/<id>.md` and
/// `epics/<id>/tasks/*.md`. A file that is not UTF-8 text is returned with
/// empty text, so the parser lists it as damaged. A file that cannot be
/// read, or is larger than [`super::FILE_LIMIT`], is returned as the error.
type RecordTexts = Vec<(String, Result<String, String>)>;
fn records_at(repo: &Repository, commit: Oid) -> Result<(RecordTexts, RecordTexts), String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|c| c.tree())
        .map_err(|e| format!("cannot read the tree of {commit}: {e}"))?;
    let text = |entry: &git2::TreeEntry<'_>| {
        super::read_blob_limited(repo, entry.id())
            .map(|bytes| String::from_utf8(bytes).unwrap_or_default())
    };
    let subtree = |path: &str| {
        tree.get_path(Path::new(path))
            .ok()
            .filter(|entry| entry.kind() == Some(git2::ObjectType::Tree))
            .and_then(|entry| entry.to_object(repo).ok())
            .and_then(|object| object.into_tree().ok())
    };
    let markdown = |folder: &str, out: &mut RecordTexts| {
        if let Some(found) = subtree(folder) {
            for entry in &found {
                let Ok(name) = entry.name() else { continue };
                let markdown_file = Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
                if entry.kind() == Some(git2::ObjectType::Blob) && markdown_file {
                    out.push((format!("{folder}/{name}"), text(&entry)));
                }
            }
        }
    };
    let mut tasks = Vec::new();
    let mut epics = Vec::new();
    markdown("project-management/tasks", &mut tasks);
    markdown("project-management/epics", &mut epics);
    if let Some(folder) = subtree("project-management/epics") {
        for entry in &folder {
            let Ok(name) = entry.name() else { continue };
            if entry.kind() != Some(git2::ObjectType::Tree) {
                continue;
            }
            let nested = format!("project-management/epics/{name}");
            if let Ok(file) = tree.get_path(Path::new(&format!("{nested}/{name}.md"))) {
                if file.kind() == Some(git2::ObjectType::Blob) {
                    epics.push((format!("{nested}/{name}.md"), text(&file)));
                }
            }
            markdown(&format!("{nested}/tasks"), &mut tasks);
        }
    }
    // CHECK: the same order as `ids::sort_id_paths`.
    let by_id = |a: &(String, Result<String, String>), b: &(String, Result<String, String>)| {
        let stem = |p: &str| {
            Path::new(p)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        };
        super::id_order(&stem(&a.0))
            .cmp(&super::id_order(&stem(&b.0)))
            .then_with(|| a.0.cmp(&b.0))
    };
    tasks.sort_by(by_id);
    epics.sort_by(by_id);
    Ok((tasks, epics))
}

/// Every task branch, local and remote-tracking, by the `merge` naming rule.
/// The value is `(full ref name, short branch name, head)`.
fn task_branches(repo: &Repository) -> BTreeMap<String, Vec<(String, String, Oid)>> {
    let mut found: BTreeMap<String, Vec<(String, String, Oid)>> = BTreeMap::new();
    let Ok(branches) = repo.branches(None) else {
        return found;
    };
    for (branch, kind) in branches.flatten() {
        let Ok(full) = branch.get().name().map(str::to_string) else {
            continue; // a name that is not UTF-8 names no task
        };
        let short = match kind {
            BranchType::Local => full.trim_start_matches("refs/heads/").to_string(),
            // refs/remotes/<remote>/<branch>; CHECK: remotes with a slash
            BranchType::Remote => full
                .trim_start_matches("refs/remotes/")
                .split_once('/')
                .map(|(_, rest)| rest.to_string())
                .unwrap_or_default(),
        };
        let (Some(task), Some(oid)) = (merge::task_of_branch(&short), branch.get().target()) else {
            continue;
        };
        found.entry(task).or_default().push((full, short, oid));
    }
    for heads in found.values_mut() {
        heads.sort();
    }
    found
}

/// The branch head of a task: one commit, or `Err` when branches disagree.
/// Returns the full ref name, the short branch name and the head.
fn branch_head(
    heads: Option<&Vec<(String, String, Oid)>>,
) -> Result<Option<(String, String, Oid)>, String> {
    let Some(heads) = heads else { return Ok(None) };
    let commits: BTreeSet<Oid> = heads.iter().map(|(_, _, oid)| *oid).collect();
    match commits.len() {
        0 => Ok(None),
        1 => Ok(heads.first().cloned()),
        _ => Err(format!(
            "branches disagree: {}",
            heads
                .iter()
                .map(|(name, _, oid)| format!("{name} at {oid}"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The record status as text, from a record's front matter.
fn status_of(text: &str) -> Option<RecordStatus> {
    text.lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .find_map(|line| line.strip_prefix("status:"))
        .map(|rest| rest.split('#').next().unwrap_or_default().trim())
        .and_then(|word| match word {
            "todo" => Some(RecordStatus::Todo),
            "blocked" => Some(RecordStatus::Blocked),
            "in_progress" => Some(RecordStatus::InProgress),
            "complete" => Some(RecordStatus::Complete),
            "cancelled" => Some(RecordStatus::Cancelled),
            _ => None,
        })
}

/// The `reviewed` commit of the active acceptance block of a record body.
fn reviewed_of(body: &str) -> Option<String> {
    crate::workgraph::record_text::acceptance_blocks(body)
        .into_iter()
        .filter(|block| !block.is_superseded())
        .find_map(|block| block.parsed.ok().map(|parsed| parsed.reviewed))
        .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Full test runs readable on this machine, keyed by revision.
/// CHECK: `testing::delivery::durable_relative` is `pub`; run.json fields
/// `revision`, `mode`, `passed`, `complete`, `outcomes[].name/state`.
struct GateRuns {
    by_revision: BTreeMap<String, Vec<(String, serde_json::Value)>>,
    unreadable: Option<String>,
}

/// The folder under `home` that holds this repository's durable full runs,
/// as `codeflow test` writes it. CHECK: `testing::delivery` is private to
/// `testing` today; it becomes `pub(crate) mod delivery`.
#[must_use]
pub fn gate_runs_dir(repo_root: &Path, home: &Path) -> PathBuf {
    home.join(crate::testing::delivery::durable_relative(repo_root))
}

fn gate_runs(repo_root: &Path, home: Option<&Path>) -> GateRuns {
    let Some(home) = home else {
        return GateRuns {
            by_revision: BTreeMap::new(),
            unreadable: Some("no CodeFlow home on this machine".to_string()),
        };
    };
    let dir = gate_runs_dir(repo_root, home);
    let mut by_revision: BTreeMap<String, Vec<(String, serde_json::Value)>> = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return GateRuns {
            by_revision,
            unreadable: None, // no runs yet
        };
    };
    let mut names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
    names.sort();
    for name in names {
        let path = dir.join(&name).join("run.json");
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            continue;
        };
        if value["mode"] != "full" {
            continue;
        }
        if let Some(revision) = value["revision"].as_str() {
            by_revision
                .entry(revision.to_string())
                .or_default()
                .push((name.to_string_lossy().into_owned(), value.clone()));
        }
    }
    GateRuns {
        by_revision,
        unreadable: None,
    }
}

/// Whether `commit` changes, against its first parent, at least one file
/// and only files under `project-management/`. False when it cannot be
/// read, so an unreadable merge never gets the records note.
fn changes_only_records(repo: &Repository, commit: Oid) -> bool {
    let Ok(commit) = repo.find_commit(commit) else {
        return false;
    };
    let Ok(parents) = crate::workgraph::history::parents(repo, &commit) else {
        return false;
    };
    let Some(first) = parents.first() else {
        return false;
    };
    let Ok(parent) = repo.find_commit(*first) else {
        return false;
    };
    let (Ok(old), Ok(new)) = (parent.tree(), commit.tree()) else {
        return false;
    };
    let Ok(diff) = repo.diff_tree_to_tree(Some(&old), Some(&new), None) else {
        return false;
    };
    diff.deltas().len() > 0
        && diff.deltas().all(|delta| {
            [delta.old_file().path(), delta.new_file().path()]
                .into_iter()
                .flatten()
                .all(|path| path.starts_with("project-management"))
        })
}

/// The head and each ancestor reached through single-parent commits that
/// change only `record` (the task's own record file). A review or test of
/// one of these covers the head: the closeout that records a review is a
/// records-only commit on top of the reviewed one, as the acceptance
/// binding already requires. Stops at a merge, a shallow boundary or after
/// 50 commits.
fn head_equivalents(repo: &Repository, head: Oid, record: &str) -> Vec<String> {
    let mut out = vec![head.to_string()];
    let mut current = head;
    for _ in 0..50 {
        let Ok(commit) = repo.find_commit(current) else {
            break;
        };
        let Ok(parents) = crate::workgraph::history::parents(repo, &commit) else {
            break;
        };
        let [parent] = parents.as_slice() else { break };
        let Ok(parent_commit) = repo.find_commit(*parent) else {
            break;
        };
        let (Ok(old), Ok(new)) = (parent_commit.tree(), commit.tree()) else {
            break;
        };
        let Ok(diff) = repo.diff_tree_to_tree(Some(&old), Some(&new), None) else {
            break;
        };
        let only_record = diff.deltas().all(|delta| {
            [delta.old_file().path(), delta.new_file().path()]
                .into_iter()
                .flatten()
                .all(|path| path == Path::new(record))
        });
        if !only_record {
            break;
        }
        out.push(parent.to_string());
        current = *parent;
    }
    out
}

/// Whether `text` is `YYYY-MM-DDTHH:MM:SSZ`, the one time form the board
/// writes and `--as-of` accepts, so times compare as text.
fn is_utc_second(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 20
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}

/// The time a review in the record was given: the committer time of the
/// commit that first wrote it. `own` is the branch's own commits, newest
/// first; the scan goes back while the record names `reviewed` and keeps
/// the oldest such commit, so a later code change does not move the time.
/// A review that only `main`'s record names has no branch commit: `None`.
fn record_review_time(
    repo: &Repository,
    repo_root: &Path,
    own: &[String],
    record: &str,
    reviewed: &str,
) -> Option<String> {
    let mut oldest = None;
    for commit in own {
        let text = crate::workgraph::acceptance::text_at(repo_root, commit, record)
            .ok()
            .flatten();
        if text.as_deref().and_then(reviewed_of).as_deref() != Some(reviewed) {
            break; // older commits do not record this review
        }
        oldest = Some(commit.clone());
    }
    let commit = repo.find_commit(Oid::from_str(&oldest?).ok()?).ok()?;
    let seconds = commit.committer().when().seconds();
    Some(secs(seconds))
}

/// The branch's own commits, newest first: reachable from `head` and not
/// from `main`. At most 500.
fn own_commits_of(repo: &Repository, head: Oid, main_tip: Oid) -> Vec<Oid> {
    let Ok(mut walk) = crate::workgraph::history::revwalk(repo) else {
        return Vec::new();
    };
    if walk.push(head).is_err()
        || walk.hide(main_tip).is_err()
        || walk.set_sorting(git2::Sort::TOPOLOGICAL).is_err()
    {
        return Vec::new();
    }
    walk.take(500).map_while(Result::ok).collect()
}

fn run_result(value: &serde_json::Value) -> TestResult {
    match (value["passed"].as_bool(), value["complete"].as_bool()) {
        (Some(true), Some(true)) => TestResult::Passed,
        (Some(false), _) => TestResult::Failed,
        _ => TestResult::Incomplete,
    }
}

/// Everything read about one task, before any state is calculated. The
/// online pass changes `approval`, `full_test` and `lookup` only.
#[derive(Debug, Clone)]
pub struct TaskInput {
    pub id: String,
    pub title: String,
    pub epic: Option<String>,
    pub depends_on: Vec<String>,
    pub record: RecordStatus,
    pub record_word: String,
    pub priority: String,
    pub blocker: Option<String>,
    pub source: String,
    /// `(full ref, short branch name, head)`.
    pub head: Result<Option<(String, String, Oid)>, String>,
    /// See `state::TaskFacts::head_equivalents`.
    pub head_equivalents: Vec<String>,
    pub own_commits: bool,
    pub record_at_head: Option<RecordStatus>,
    /// The reviewed commit the record names.
    pub reviewed: Option<String>,
    /// The approval in force: the record's, the host's, or a disagreement.
    pub approval: Result<Option<Approval>, String>,
    pub full_test: Option<TestRun>,
    pub lookup: Lookup,
    /// The merge found by `reviewed_commit`, when that merge changes only
    /// records. Kept as a commit so an online `host_pr` answer that
    /// replaces the lookup drops the note.
    pub records_merge: Option<String>,
    /// Why readiness was not read (`--at` names a commit the checkout is
    /// not at).
    pub readiness_unread: Option<String>,
    pub readiness: Option<(String, String)>,
    pub readiness_holds: bool,
}

impl TaskInput {
    #[must_use]
    pub fn head_oid(&self) -> Option<Oid> {
        self.head
            .as_ref()
            .ok()
            .cloned()
            .flatten()
            .map(|(_, _, oid)| oid)
    }

    #[must_use]
    pub fn facts(&self) -> TaskFacts {
        TaskFacts {
            id: self.id.clone(),
            epic: self.epic.clone(),
            record: self.record,
            record_at_head: self.record_at_head,
            branch_head: self
                .head
                .clone()
                .map(|h| h.map(|(_, _, oid)| oid.to_string())),
            head_equivalents: self.head_equivalents.clone(),
            own_commits: self.own_commits,
            merge: self.lookup.clone(),
            merge_records_only: match &self.lookup {
                Lookup::Found(found) => {
                    found.found_by == merge::FoundBy::ReviewedCommit
                        && self.records_merge.as_deref() == Some(found.commit.as_str())
                }
                _ => false,
            },
            approved: self
                .approval
                .clone()
                .map(|a| a.map(|approval| approval.commit)),
            full_test: Ok(self.full_test.as_ref().map(|run| FullTest {
                commit: run.commit.clone(),
                passed: run.result == TestResult::Passed,
            })),
            readiness_holds: self.readiness_holds,
            readiness_unread: self.readiness_unread.clone(),
        }
    }
}

/// What `gather` read, before states are calculated.
pub struct Gathered {
    pub repo: Repository,
    pub head_sha: String,
    pub commit_time: String,
    pub branch: Option<String>,
    pub dirty: bool,
    pub shallow: bool,
    pub main: Option<(String, Oid, Option<String>)>,
    pub index: Option<MergeIndex>,
    pub tasks: BTreeMap<String, TaskInput>,
    pub epics: Vec<(PathBuf, crate::models::Epic, String)>,
    pub damaged: Vec<DamagedRecord>,
    pub gate_runs_unreadable: Option<String>,
    pub main_tests: Result<BTreeMap<String, bool>, String>,
}

fn record_word(status: crate::models::TaskStatus) -> (RecordStatus, &'static str) {
    match status {
        crate::models::TaskStatus::Todo => (RecordStatus::Todo, "todo"),
        crate::models::TaskStatus::Blocked => (RecordStatus::Blocked, "blocked"),
        crate::models::TaskStatus::InProgress => (RecordStatus::InProgress, "in_progress"),
        crate::models::TaskStatus::Complete => (RecordStatus::Complete, "complete"),
        crate::models::TaskStatus::Cancelled => (RecordStatus::Cancelled, "cancelled"),
    }
}

/// Read every source this machine holds. No network, no host.
///
/// # Errors
/// When `repo_root` is not a readable Git repository.
#[allow(clippy::too_many_lines)]
pub fn gather(repo_root: &Path, home: Option<&Path>, at: Option<&str>) -> Result<Gathered, String> {
    let repo =
        Repository::open(repo_root).map_err(|e| format!("cannot open the repository: {e}"))?;
    // In a block, so the borrows of `repo` end before it moves into
    // `Gathered` (`Reference` and `Commit` implement `Drop`).
    let (checkout_sha, checkout_time, checkout_branch) = {
        let head = repo.head().map_err(|e| format!("cannot read HEAD: {e}"))?;
        let head_commit = head
            .peel_to_commit()
            .map_err(|e| format!("cannot read HEAD: {e}"))?;
        let seconds = head_commit.committer().when().seconds();
        (
            head_commit.id().to_string(),
            secs(seconds),
            head.is_branch()
                .then(|| head.shorthand().ok().map(str::to_string))
                .flatten(),
        )
    };
    // CHECK: reuse `acceptance::worktree_changes` for the dirty flag.
    let checkout_dirty = !crate::workgraph::acceptance::worktree_changes(&repo)
        .map_err(|e| format!("cannot read the working tree: {e}"))?
        .is_empty();
    let shallow = repo.is_shallow();

    let mut main = main_ref(&repo);
    // `--at`: the board describes the named commit of main. The stamp, the
    // merge index, the main tests, the release tags, the goal and the
    // records are read at it; the working tree is not read.
    let named = match at {
        Some(text) => {
            let (name, tip, fetched) = main.clone().ok_or_else(|| {
                format!("--at {text}: there is no main branch here to check the commit against")
            })?;
            let commit = named_commit_of_main(&repo, text, &name, tip)?;
            main = Some((name, commit, fetched));
            Some(commit)
        }
        None => None,
    };
    let (head_sha, commit_time, branch, dirty) = match (named, &main) {
        (Some(commit), Some((name, _, _))) => {
            let time = repo
                .find_commit(commit)
                .map(|c| secs(c.committer().when().seconds()))
                .map_err(|e| format!("cannot read {commit}: {e}"))?;
            let short = name
                .trim_start_matches("refs/heads/")
                .trim_start_matches("refs/remotes/");
            (commit.to_string(), time, Some(short.to_string()), false)
        }
        _ => (
            checkout_sha.clone(),
            checkout_time,
            checkout_branch,
            checkout_dirty,
        ),
    };
    // Readiness reads the working tree. It describes the named commit only
    // when the checkout is that commit with no changes.
    let readiness_unread = match named {
        Some(commit) if commit.to_string() != checkout_sha || checkout_dirty => Some(format!(
            "readiness is read from the working tree at {checkout_sha}{}, not from {commit}",
            if checkout_dirty { " with changes" } else { "" }
        )),
        _ => None,
    };
    let index = main
        .as_ref()
        .map(|(_, tip, _)| MergeIndex::build(&repo, *tip));
    let branches = task_branches(&repo);
    let runs = gate_runs(repo_root, home);

    // Records, one file at a time, so a damaged record does not hide the
    // others. CHECK: `MarkdownStore` gains `pub fn read_task_file(path)`
    // and `read_epic_file(path)` returning `(record, body)`; `scan` stops at
    // the first error today.
    let pm = repo_root.join("project-management");
    // A path from the tree of a named commit is already relative.
    let relative = |path: &Path| {
        path.strip_prefix(repo_root)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    let mut damaged = Vec::new();
    let mut task_records = Vec::new();
    let mut epics = Vec::new();
    if let Some(commit) = named {
        let (task_texts, epic_texts) = records_at(&repo, commit)?;
        for (path, text) in task_texts {
            let parsed = text.and_then(|text| {
                crate::workgraph::store::MarkdownStore::parse_task_text(&path, &text)
                    .map_err(|error| error.to_string())
            });
            match parsed {
                Ok(found) => task_records.push((PathBuf::from(path), found)),
                Err(error) => damaged.push(DamagedRecord { path, error }),
            }
        }
        for (path, text) in epic_texts {
            let parsed = text.and_then(|text| {
                crate::workgraph::store::MarkdownStore::parse_epic_text(&path, &text)
                    .map_err(|error| error.to_string())
            });
            match parsed {
                Ok((epic, body)) => epics.push((PathBuf::from(path), epic, body)),
                Err(error) => damaged.push(DamagedRecord { path, error }),
            }
        }
    } else {
        for path in crate::workgraph::layout::task_record_files(&pm).unwrap_or_default() {
            match crate::workgraph::store::MarkdownStore::read_task_file(&path) {
                Ok(found) => task_records.push((path, found)),
                Err(error) => damaged.push(DamagedRecord {
                    path: relative(&path),
                    error: error.to_string(),
                }),
            }
        }
        for path in crate::workgraph::layout::epic_record_files(&pm).unwrap_or_default() {
            match crate::workgraph::store::MarkdownStore::read_epic_file(&path) {
                Ok((epic, body)) => epics.push((path, epic, body)),
                Err(error) => damaged.push(DamagedRecord {
                    path: relative(&path),
                    error: error.to_string(),
                }),
            }
        }
    }
    damaged.sort_by(|a, b| a.path.cmp(&b.path));
    epics.sort_by(|a, b| super::id_order(&a.1.id).cmp(&super::id_order(&b.1.id)));

    let readiness = if readiness_unread.is_some() {
        None
    } else {
        crate::workgraph::readiness::backlog(repo_root).ok()
    };
    let suffix = if dirty { "+uncommitted" } else { "" };

    let mut tasks = BTreeMap::new();
    for (path, (task, body)) in task_records {
        let id = task.id.clone();
        let rel = relative(&path);
        let head = branch_head(branches.get(&id));
        let head_oid = head.as_ref().ok().cloned().flatten().map(|(_, _, oid)| oid);
        let own_commits = match (head_oid, &index) {
            (Some(oid), Some(index)) => !index.on_first_parent(oid),
            _ => false,
        };
        // The record at the branch head, for `needs_review` and approval.
        let at_head = head_oid.and_then(|oid| {
            crate::workgraph::acceptance::text_at(repo_root, &oid.to_string(), &rel)
                .ok()
                .flatten()
        });
        let reviewed = at_head
            .as_deref()
            .and_then(reviewed_of)
            .or_else(|| reviewed_of(&body));
        let reviewed_oid = reviewed.as_deref().and_then(|s| Oid::from_str(s).ok());
        let lookup = match &index {
            Some(index) => index.lookup(&id, head_oid, reviewed_oid),
            None => Lookup::Unknown("no main branch here".to_string()),
        };
        let records_merge = match &lookup {
            Lookup::Found(found) if found.found_by == merge::FoundBy::ReviewedCommit => {
                Oid::from_str(&found.commit)
                    .ok()
                    .filter(|oid| changes_only_records(&repo, *oid))
                    .map(|oid| oid.to_string())
            }
            _ => None,
        };
        let equivalents = head_oid
            .map(|oid| head_equivalents(&repo, oid, &rel))
            .unwrap_or_default();
        // The branch's own commits, walked once for the full run and the
        // review time below.
        let own = match (head_oid, &main) {
            (Some(oid), Some((_, tip, _))) => Some(own_commits_of(&repo, oid, *tip)),
            _ => None,
        };
        // The newest local full run of any commit of the branch's own;
        // `state` decides whether it covers the head.
        let full_test = own.as_ref().and_then(|own| {
            own.iter().find_map(|commit| {
                runs.by_revision
                    .get(&commit.to_string())
                    .and_then(|list| list.last())
                    .map(|(run, value)| TestRun {
                        commit: commit.to_string(),
                        kind: TestKind::LocalFull,
                        result: run_result(value),
                        run: run.clone(),
                        time: missing(
                            ReasonKey::NoTime,
                            "the local run record holds no time",
                            Some(&format!("run:{run}")),
                            Some(Visibility::ThisMachine),
                        ),
                    })
            })
        });
        let review_time = match (&own, reviewed.as_deref()) {
            (Some(own), Some(commit)) => {
                let own: Vec<String> = own.iter().map(Oid::to_string).collect();
                record_review_time(&repo, repo_root, &own, &rel, commit)
            }
            _ => None,
        }
        .map_or_else(
            || {
                missing(
                    ReasonKey::NoTime,
                    "no commit on the task branch records this review",
                    Some("git"),
                    Some(Visibility::Repository),
                )
            },
            |time| known(time, "git", Visibility::Repository),
        );
        let entry = readiness
            .as_ref()
            .and_then(|b| b.entries.iter().find(|e| e.task_id == id));
        let (record, word) = record_word(task.status);
        let input = TaskInput {
            id: id.clone(),
            title: task.title.clone(),
            epic: task.epic_id.clone(),
            depends_on: task.depends_on.clone(),
            record,
            record_word: word.to_string(),
            priority: task.priority.trim().to_string(),
            blocker: crate::workgraph::record_text::parse_blocker(&body).map(|b| b.reason),
            source: format!("record:{rel}@{head_sha}{suffix}"),
            head,
            head_equivalents: equivalents,
            own_commits,
            record_at_head: at_head.as_deref().and_then(status_of),
            reviewed: reviewed.clone(),
            approval: Ok(reviewed.map(|commit| Approval {
                commit,
                by: ApprovedBy::Record,
                time: review_time,
            })),
            full_test,
            lookup,
            records_merge,
            readiness_unread: readiness_unread.clone(),
            readiness: entry.map(|e| (e.state.as_str().to_string(), e.reason.clone())),
            readiness_holds: entry.is_some_and(|e| {
                matches!(
                    e.state,
                    crate::workgraph::readiness::State::Waiting
                        | crate::workgraph::readiness::State::Blocked
                )
            }),
        };
        tasks.insert(id, input);
    }

    // The full run of the main commit read, for `test:` proofs.
    let main_tests = match &main {
        Some((_, tip, _)) => runs
            .by_revision
            .get(&tip.to_string())
            .and_then(|list| list.last())
            .map(|(_, v)| {
                v["outcomes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| Some((o["name"].as_str()?.to_string(), o["state"] == "passed")))
                    .collect()
            })
            .ok_or_else(|| {
                format!("no full test run of main at {tip} under the CodeFlow home on this machine")
            }),
        None => Err("no main branch here".to_string()),
    };

    Ok(Gathered {
        repo,
        head_sha,
        commit_time,
        branch,
        dirty,
        shallow,
        main,
        index,
        tasks,
        epics,
        damaged,
        gate_runs_unreadable: runs.unreadable,
        main_tests,
    })
}

/// Build the board. Never fails on a missing source: each gap becomes a
/// fact with its reason.
///
/// # Errors
/// When `repo_root` is not a readable Git repository.
pub fn collect(repo_root: &Path, options: &Options) -> Result<Board, String> {
    let host: Option<&dyn super::online::BoardHost> = if options.offline {
        None
    } else {
        Some(&super::online::GhBoardHost)
    };
    collect_with(repo_root, options, host, &crate::registry::rfc3339_now())
}

/// `collect` with a chosen host and clock. `host: None` is the offline
/// export: no host is asked.
///
/// # Errors
/// When `repo_root` is not a readable Git repository.
pub fn collect_with(
    repo_root: &Path,
    options: &Options,
    host: Option<&dyn super::online::BoardHost>,
    now: &str,
) -> Result<Board, String> {
    if let Some(as_of) = &options.as_of {
        if !is_utc_second(as_of) {
            return Err(format!(
                "--as-of {as_of}: give UTC as YYYY-MM-DDTHH:MM:SSZ, such as 2026-12-26T14:00:00Z"
            ));
        }
    }
    // The export only reads Git, so one snapshot of the history metadata
    // serves every parent read; without it each read checks the metadata
    // again, once per commit of every merge.
    let _judgment = crate::workgraph::history::judgment();
    let mut gathered = gather(repo_root, options.home.as_deref(), options.at.as_deref())?;
    let applied =
        host.map(|host| super::online::read_and_apply(host, repo_root, &mut gathered, now));
    assemble(repo_root, gathered, options, applied)
}

#[allow(clippy::too_many_lines)]
fn task_view(input: &TaskInput, facts: &TaskFacts, offline: bool) -> TaskView {
    let id = &input.id;
    let source = input.source.as_str();
    let state_value = state::task_state(facts);
    let (ready, ready_reasons) = state::ready_to_merge(facts);
    TaskView {
        id: id.clone(),
        title: input.title.clone(),
        epic: input.epic.clone(),
        record_status: known(input.record_word.clone(), source, Visibility::Repository),
        readiness: Calculated {
            value: input.readiness.as_ref().map(|(state, _)| state.clone()),
            // Readiness leaves `reason` empty for a ready or active task.
            reasons: match (&input.readiness_unread, &input.readiness) {
                (Some(why), _) => vec![reason(ReasonKey::SourceOld, why.clone())],
                (None, Some((_, why))) if !why.is_empty() => {
                    vec![reason(ReasonKey::Waiting, why.clone())]
                }
                _ => Vec::new(),
            },
        },
        blockers: known(input.blocker.clone().into_iter().collect(), source, Visibility::Repository),
        depends_on: input.depends_on.clone(),
        // TSK-1792 adds `assignees`; until it is on main this version
        // cannot read people.
        people: not_supported(),
        priority: if input.priority.is_empty() {
            missing(
                ReasonKey::NoRecordPriority,
                "no priority in the record",
                Some(source),
                Some(Visibility::Repository),
            )
        } else {
            known(input.priority.clone(), source, Visibility::Repository)
        },
        facts: TaskFactsView {
            branch_head: match &input.head {
                Ok(Some((name, _, oid))) => known(
                    BranchHead {
                        reference: name.clone(),
                        commit: oid.to_string(),
                    },
                    "git",
                    if name.starts_with("refs/remotes/") {
                        Visibility::Host
                    } else {
                        Visibility::ThisMachine
                    },
                ),
                Ok(None) => missing(
                    ReasonKey::NoBranch,
                    format!("no local or remote-tracking branch carries {id}"),
                    Some("git"),
                    None,
                ),
                Err(why) => missing(ReasonKey::BranchesDisagree, why.clone(), Some("git"), None),
            },
            merge_on_main: match &input.lookup {
                Lookup::Found(found) => known(
                    found.clone(),
                    if found.found_by == merge::FoundBy::HostPr { "host" } else { "git" },
                    if found.found_by == merge::FoundBy::HostPr {
                        Visibility::Host
                    } else {
                        Visibility::Repository
                    },
                ),
                Lookup::NotFound => missing(
                    ReasonKey::NoMerge,
                    format!("no commit on the first-parent history of main matches a rule for {id}; the history was read in full"),
                    Some("git"),
                    Some(Visibility::Repository),
                ),
                Lookup::Unknown(why) => missing(
                    ReasonKey::ShallowHistory,
                    why.clone(),
                    Some("git"),
                    Some(Visibility::Repository),
                ),
            },
            approved_commit: match &input.approval {
                Ok(Some(approval)) => match approval.by {
                    ApprovedBy::Record => known(approval.clone(), source, Visibility::Repository),
                    ApprovedBy::HostReview => known(approval.clone(), "host", Visibility::Host),
                },
                Ok(None) => missing(
                    ReasonKey::NoApproval,
                    if offline {
                        "no acceptance block names a reviewed commit; host not read: --offline"
                    } else {
                        "no acceptance block names a reviewed commit and no approving review on the host"
                    },
                    Some(source),
                    Some(Visibility::Repository),
                ),
                Err(why) => missing(ReasonKey::ApprovalDisagrees, why.clone(), Some(source), None),
            },
            last_full_test: match &input.full_test {
                Some(run) => match run.kind {
                    TestKind::LocalFull => known(run.clone(), "gate-runs", Visibility::ThisMachine),
                    TestKind::HostedCi => known(run.clone(), "host", Visibility::Host),
                },
                None => missing(
                    ReasonKey::NoFullTest,
                    "no full test run of the branch head under the CodeFlow home on this machine",
                    Some("gate-runs"),
                    Some(Visibility::ThisMachine),
                ),
            },
        },
        on_main: match &input.lookup {
            Lookup::Found(found) => Calculated {
                value: OnMainValue::Proven,
                reasons: vec![reason(
                    ReasonKey::MergeFound,
                    format!("{} at {}", found.found_by.as_str(), found.commit),
                )],
            },
            Lookup::Unknown(why) => Calculated {
                value: OnMainValue::Unknown,
                reasons: vec![reason(ReasonKey::ShallowHistory, why.clone())],
            },
            Lookup::NotFound => Calculated {
                value: OnMainValue::NotFound,
                reasons: vec![reason(
                    ReasonKey::NoMerge,
                    format!("no merge on main names {id} by any rule"),
                )],
            },
        },
        ready_to_merge: Calculated {
            value: match ready {
                Some(true) => YesNo::Yes,
                Some(false) => YesNo::No,
                None => YesNo::Unknown,
            },
            reasons: ready_reasons,
        },
        not_proven: state::not_proven(facts),
        state: state_value,
    }
}

fn epic_word(status: crate::models::EpicStatus) -> &'static str {
    // CHECK: the variant names of `EpicStatus`.
    use crate::models::EpicStatus as S;
    match status {
        S::Draft => "draft",
        S::Planning => "planning",
        S::InProgress => "in_progress",
        S::Blocked => "blocked",
        S::Complete => "complete",
        S::Cancelled => "cancelled",
        S::Archived => "archived",
    }
}

/// Calculate every state and build the document.
#[allow(clippy::too_many_lines)]
fn assemble(
    repo_root: &Path,
    gathered: Gathered,
    options: &Options,
    host: Option<super::online::Applied>,
) -> Result<Board, String> {
    let Gathered {
        repo,
        head_sha,
        commit_time,
        branch,
        dirty,
        shallow,
        main,
        index,
        tasks,
        epics,
        damaged,
        gate_runs_unreadable,
        main_tests,
    } = gathered;

    let mut facts = Facts {
        main_tests,
        releases: release_tags(&repo, index.as_ref()),
        ..Facts::default()
    };
    for input in tasks.values() {
        facts.tasks.insert(input.id.clone(), input.facts());
        if let Some(epic) = &input.epic {
            facts
                .epics
                .entry(epic.clone())
                .or_default()
                .push(input.id.clone());
        }
    }
    let mut views: Vec<TaskView> = tasks
        .values()
        .map(|input| task_view(input, &facts.tasks[&input.id], options.offline))
        .collect();
    views.sort_by(|a, b| super::id_order(&a.id).cmp(&super::id_order(&b.id)));
    for ids in facts.epics.values_mut() {
        ids.sort_by(|a, b| super::id_order(a).cmp(&super::id_order(b)));
    }

    let suffix = if dirty { "+uncommitted" } else { "" };
    let epic_views: Vec<EpicView> = epics
        .iter()
        .map(|(path, epic, body)| {
            let rel = path
                .strip_prefix(repo_root)
                .unwrap_or(path)
                .display()
                .to_string();
            let source = format!("record:{rel}@{head_sha}{suffix}");
            let ids = facts.epics.get(&epic.id).cloned().unwrap_or_default();
            let parts = ids
                .iter()
                .filter_map(|t| facts.tasks.get(t))
                .filter_map(|t| state::task_state(t).map(|s| (t.id.clone(), s)))
                .collect();
            EpicView {
                id: epic.id.clone(),
                title: epic.title.clone(),
                record_status: known(
                    epic_word(epic.status).to_string(),
                    &source,
                    Visibility::Repository,
                ),
                blockers: known(
                    crate::workgraph::record_text::parse_blocker(body)
                        .map(|b| vec![b.reason])
                        .unwrap_or_default(),
                    &source,
                    Visibility::Repository,
                ),
                people: not_supported(),
                priority: if epic.priority.trim().is_empty() {
                    missing(
                        ReasonKey::NoRecordPriority,
                        "no priority in the record",
                        Some(&source),
                        Some(Visibility::Repository),
                    )
                } else {
                    known(
                        epic.priority.trim().to_string(),
                        &source,
                        Visibility::Repository,
                    )
                },
                target_date: not_supported(),
                tasks: ids,
                state: state::combine(parts),
            }
        })
        .collect();

    // The goal, read from main by the goal-record session's `goal::view`.
    // The time staleness is judged against; the goal judges count ages by it.
    let as_of = options.as_of.clone().unwrap_or_else(|| commit_time.clone());
    // `--at` reads no working tree, so it names no proposal.
    let working = if options.at.is_some() {
        None
    } else {
        super::goal::working_text(repo_root)
    };
    let goal = super::goal::view(
        &repo,
        working.as_deref(),
        main.as_ref().map(|(name, tip, _)| (name.as_str(), *tip)),
        &facts,
        &as_of,
    );

    let state_of = |v: &TaskView| v.state.as_ref().map(|s| s.value);
    let counts = Counts {
        tasks: views.len(),
        done: views
            .iter()
            .filter(|v| state_of(v) == Some(State::Done))
            .count(),
        not_proven: views.iter().filter(|v| v.not_proven).count(),
        unknown: views
            .iter()
            .filter(|v| state_of(v) == Some(State::Unknown))
            .count(),
    };

    let (host_read, host_source, main_test, pull_requests) = match host {
        None => (
            None,
            Source {
                id: "host".into(),
                read: false,
                visibility: Visibility::Host,
                missing: Some(reason(ReasonKey::HostNotRead, "host not read: --offline")),
            },
            offline_host(),
            offline_host(),
        ),
        Some(applied) => (
            applied.read,
            applied.source,
            applied.main_test,
            applied.pull_requests,
        ),
    };

    let mut board = Board {
        schema: doc::SCHEMA.to_string(),
        repository: RepoStamp {
            commit: head_sha,
            branch,
            commit_time: commit_time.clone(),
            as_of,
            uncommitted_changes: dirty,
            main: match &main {
                Some((name, tip, fetched)) => known(
                    MainRef {
                        reference: name.clone(),
                        commit: tip.to_string(),
                        fetched_at: fetched.clone(),
                    },
                    "git",
                    if name.starts_with("refs/remotes/") {
                        Visibility::Host
                    } else {
                        Visibility::ThisMachine
                    },
                ),
                None => missing(
                    ReasonKey::NoMerge,
                    "no origin/main and no main branch",
                    Some("git"),
                    None,
                ),
            },
            shallow,
            codeflow_version: options.codeflow_version.clone(),
            codeflow_source: options.codeflow_source.clone(),
            mode: if options.offline {
                Mode::Offline
            } else {
                Mode::Online
            },
            host: host_read,
            people: super::people::policy(repo_root),
        },
        sources: vec![
            Source {
                id: "gate-runs".into(),
                read: gate_runs_unreadable.is_none(),
                visibility: Visibility::ThisMachine,
                missing: gate_runs_unreadable.map(|d| reason(ReasonKey::NoFullTest, d)),
            },
            Source {
                id: "git".into(),
                read: true,
                visibility: Visibility::Repository,
                missing: index
                    .as_ref()
                    .and_then(MergeIndex::incomplete)
                    .map(|d| reason(ReasonKey::ShallowHistory, d)),
            },
            host_source,
            Source {
                id: "records".into(),
                read: true,
                visibility: Visibility::Repository,
                missing: None,
            },
        ],
        goal,
        epics: epic_views,
        tasks: views,
        damaged_records: damaged,
        main_test,
        pull_requests,
        counts,
        digest: String::new(),
    };
    board.digest = doc::digest(&board).map_err(|e| e.to_string())?;
    Ok(board)
}

/// Tags that point to a commit on `main`'s first-parent history.
fn release_tags(repo: &Repository, index: Option<&MergeIndex>) -> Result<Vec<String>, String> {
    let index = index.ok_or("no main branch here")?;
    let names = repo
        .tag_names(None)
        .map_err(|e| format!("cannot read tags: {e}"))?;
    let mut tags = Vec::new();
    for name in names.iter().flatten() {
        let Ok(object) = repo.revparse_single(&format!("refs/tags/{name}")) else {
            continue;
        };
        let Ok(commit) = object.peel_to_commit() else {
            continue;
        };
        if index.on_first_parent(commit.id()) {
            tags.push(name.to_string());
        }
    }
    tags.sort();
    Ok(tags)
}
