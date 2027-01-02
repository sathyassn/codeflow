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
#[allow(clippy::too_many_lines)]
fn records_at(repo: &Repository, commit: Oid) -> Result<(RecordTexts, RecordTexts), String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|c| c.tree())
        .map_err(|e| format!("cannot read the tree of {commit}: {e}"))?;
    // A link's blob holds its target, never a record: it is damaged.
    let text = |entry: &git2::TreeEntry<'_>| {
        if entry.filemode() == i32::from(git2::FileMode::Link) {
            return Err("a symbolic link; CodeFlow never reads records through one".to_string());
        }
        super::read_blob_limited(repo, entry.id())
            .map(|bytes| String::from_utf8(bytes).unwrap_or_default())
            .map_err(|failure| fixed_git_reason(&failure))
    };
    // A folder: `Ok(None)` only when the commit has no such path. A path
    // that is a link, a file or anything else but a folder, or that cannot
    // be read, is an error, so it never reads as an empty folder.
    let subtree = |path: &str| {
        let entry = match tree.get_path(Path::new(path)) {
            Ok(entry) => entry,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
            Err(error) => {
                return Err(format!(
                    "the folder cannot be read at {commit} ({:?})",
                    error.code()
                ))
            }
        };
        if entry.kind() != Some(git2::ObjectType::Tree) {
            return Err(format!(
                "not a folder at {commit}: a link, a file or a submodule; CodeFlow reads no records through one"
            ));
        }
        entry
            .to_object(repo)
            .and_then(|object| object.peel_to_tree())
            .map(Some)
            .map_err(|error| format!("the folder cannot be read at {commit} ({:?})", error.code()))
    };
    // Each unreadable folder or entry goes into the task list as an error,
    // so it is listed as damaged and counts as an unread task of any epic.
    let markdown = |folder: &str, out: &mut RecordTexts, unread: &mut RecordTexts| {
        let found = match subtree(folder) {
            Ok(Some(found)) => found,
            Ok(None) => return,
            Err(error) => {
                unread.push((folder.to_string(), Err(error)));
                return;
            }
        };
        for entry in &found {
            let Ok(name) = entry.name() else {
                unread.push((
                    folder.to_string(),
                    Err(format!(
                        "an entry of the folder at {commit} has a name that is not UTF-8"
                    )),
                ));
                continue;
            };
            let markdown_file = Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
            if !markdown_file {
                continue;
            }
            let path = format!("{folder}/{name}");
            if entry.kind() == Some(git2::ObjectType::Blob) {
                out.push((path, text(&entry)));
            } else {
                unread.push((path, Err(format!("not a file at {commit}"))));
            }
        }
    };
    let mut tasks = Vec::new();
    let mut epics = Vec::new();
    let mut unread = Vec::new();
    match subtree("project-management") {
        Ok(None) => {}
        Err(error) => unread.push(("project-management".to_string(), Err(error))),
        Ok(Some(_)) => {
            markdown("project-management/tasks", &mut tasks, &mut unread);
            markdown("project-management/epics", &mut epics, &mut unread);
            match subtree("project-management/epics") {
                // No folder, or one already named by the walk of its records
                // above.
                Ok(None) | Err(_) => {}
                Ok(Some(folder)) => {
                    for entry in &folder {
                        let Ok(name) = entry.name() else { continue };
                        let nested = format!("project-management/epics/{name}");
                        match entry.kind() {
                            Some(git2::ObjectType::Tree) => {}
                            // A record file, read above.
                            Some(git2::ObjectType::Blob)
                                if entry.filemode() != i32::from(git2::FileMode::Link) =>
                            {
                                continue;
                            }
                            // A link or a submodule where an epic folder may be.
                            _ => {
                                if !Path::new(name)
                                    .extension()
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                                {
                                    unread.push((
                                        nested,
                                        Err(format!(
                                            "not a folder at {commit}: a link or a submodule; CodeFlow reads no records through one"
                                        )),
                                    ));
                                }
                                continue;
                            }
                        }
                        let record = format!("{nested}/{name}.md");
                        match tree.get_path(Path::new(&record)) {
                            Ok(file) if file.kind() == Some(git2::ObjectType::Blob) => {
                                epics.push((record, text(&file)));
                            }
                            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                            Ok(_) => unread.push((record, Err(format!("not a file at {commit}")))),
                            Err(error) => unread.push((
                                record,
                                Err(format!("cannot be read at {commit} ({:?})", error.code())),
                            )),
                        }
                        markdown(&format!("{nested}/tasks"), &mut tasks, &mut unread);
                    }
                }
            }
        }
    }
    tasks.extend(unread);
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

/// Every task branch, local and remote-tracking, by the `merge` naming rule,
/// read from the bytes of each name, so a branch whose name is not UTF-8
/// after its task is still that task's branch. The value is `(full ref
/// name, short branch name, head)`, both names in their display form.
fn task_branches(repo: &Repository) -> BTreeMap<String, Vec<(String, String, Oid)>> {
    let mut found: BTreeMap<String, Vec<(String, String, Oid)>> = BTreeMap::new();
    let Ok(branches) = repo.branches(None) else {
        return found;
    };
    for (branch, kind) in branches.flatten() {
        let full = crate::git::name::reference_name(branch.get());
        let short = match kind {
            BranchType::Local => full.strip_prefix(b"refs/heads/"),
            // refs/remotes/<remote>/<branch>; CHECK: remotes with a slash
            BranchType::Remote => full.strip_prefix(b"refs/remotes/").and_then(|rest| {
                let slash = rest.bytes().iter().position(|byte| *byte == b'/')?;
                Some(crate::git::GitName::from_bytes(&rest.bytes()[slash + 1..]))
            }),
        };
        let Some(short) = short else { continue };
        let (Some(task), Some(oid)) = (merge::task_of_branch_name(&short), branch.get().target())
        else {
            continue;
        };
        found.entry(task).or_default().push((
            full.display().to_string(),
            short.display().to_string(),
            oid,
        ));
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

/// The record status as text, from a record's front matter. The value is
/// trimmed of spaces and tabs only, as YAML trims a plain scalar, so a value
/// padded with another white space character reads as no status here just
/// as the record reader refuses it.
fn status_of(text: &str) -> Option<RecordStatus> {
    text.lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .find_map(|line| line.strip_prefix("status:"))
        .map(|rest| {
            rest.split('#')
                .next()
                .unwrap_or_default()
                .trim_matches([' ', '\t'])
        })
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
/// The task records among the damaged ones, with the epic their path names
/// (`project-management/epics/<id>/tasks/`), when it names one.
/// Where a full test result would have come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TestSource {
    /// The local runs under the `CodeFlow` home.
    #[default]
    GateRuns,
    /// A check on the host.
    Host,
}

/// A damaged entry for a record list that cannot be read.
/// The reason a record file at `path` (in the repository) cannot be used,
/// in fixed words. The parser's message can quote a value of the record,
/// and an I/O or Git message a path outside the repository, so neither
/// goes out.
fn damaged_reason(path: &str, error: &crate::workgraph::store::StoreError) -> String {
    use crate::workgraph::store::StoreError;
    let why = match error {
        StoreError::Io(error) => fixed_read_reason(&error.to_string(), error.kind()),
        StoreError::Yaml { .. } => {
            "the front matter is missing or is not a valid record of this kind".to_string()
        }
        StoreError::NotFound(_) => "the file is not there".to_string(),
        StoreError::Invalid(_) | StoreError::Registry(_) => {
            "the record is not a valid work record".to_string()
        }
    };
    format!("{path}: {why}")
}

/// A read failure in fixed words: the size limit and a link are named,
/// anything else by its kind only.
pub(super) fn fixed_read_reason(message: &str, kind: std::io::ErrorKind) -> String {
    if message.contains("larger than") {
        format!("the file is larger than {} bytes", super::FILE_LIMIT)
    } else if message.contains("symbolic link") {
        "a symbolic link or junction; CodeFlow never reads records through one".to_string()
    } else {
        format!("the file cannot be read ({kind:?})")
    }
}

/// A failure of [`super::read_blob_limited`] in fixed words: Git's own
/// message can hold a path outside the repository.
fn fixed_git_reason(message: &str) -> String {
    if message.starts_with("the file is larger than") || message.ends_with("is not a file") {
        message.to_string()
    } else {
        "the file cannot be read from Git".to_string()
    }
}

fn unread_list(folder: &str, error: &std::io::Error) -> DamagedRecord {
    DamagedRecord {
        path: folder.to_string(),
        error: format!("the list of records cannot be read ({:?})", error.kind()),
    }
}

/// The damaged entries that may be task records: a task file, or a list
/// or folder that may hold some. A task file under a nested epic names its
/// epic; any other entry may belong to any epic.
fn unread_tasks(damaged: &[DamagedRecord]) -> Vec<state::UnreadTask> {
    damaged
        .iter()
        .filter_map(|record| {
            let path = record.path.as_str();
            let nested = path
                .strip_prefix("project-management/epics/")
                .and_then(|rest| rest.split_once("/tasks/"))
                .map(|(epic, _)| epic.to_string());
            let flat = path.starts_with("project-management/tasks/");
            // A list, a folder or a linked epic folder, never an epic record.
            let folder = path.starts_with("project-management")
                && Path::new(path)
                    .extension()
                    .is_none_or(|extension| extension != "md");
            (nested.is_some() || flat || folder).then(|| state::UnreadTask {
                path: path.to_string(),
                epic: nested,
            })
        })
        .collect()
}

/// The text of the record at `path` on `commit`, read under the size limit.
/// `Ok(None)` when the commit has no such file.
fn record_text_at(repo: &Repository, commit: Oid, path: &str) -> Result<Option<String>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|commit| commit.tree())
        .map_err(|error| format!("cannot read {path} at {commit} ({:?})", error.code()))?;
    let entry = match tree.get_path(Path::new(path)) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "cannot read {path} at {commit} ({:?})",
                error.code()
            ))
        }
    };
    super::refuse_link_entry(&entry, path, commit)?;
    let bytes = super::read_blob_limited(repo, entry.id()).map_err(|failure| {
        format!(
            "cannot read {path} at {commit}: {}",
            fixed_git_reason(&failure)
        )
    })?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("cannot read {path} at {commit}: not UTF-8 text"))
}

/// The commit an approving review in the record names. A record with an
/// active review that does not approve names none.
fn reviewed_of(body: &str) -> Option<String> {
    if holds_refusal(body) {
        return None;
    }
    crate::workgraph::record_text::acceptance_blocks(body)
        .into_iter()
        .filter(|block| !block.is_superseded())
        .find_map(|block| block.parsed.ok().map(|parsed| parsed.reviewed))
        .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether an active review in the record has a verdict other than
/// `approved`.
fn holds_refusal(body: &str) -> bool {
    crate::workgraph::record_text::acceptance_blocks(body)
        .iter()
        .filter(|block| !block.is_superseded())
        .filter_map(|block| block.parsed.as_ref().ok())
        .any(|parsed| parsed.verdict != "approved")
}

/// When a `run.json` file was written on this machine: epoch seconds and
/// sub-second nanoseconds. Full precision orders two runs written in the
/// same second; `secs` goes into the board's UTC timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct WrittenTime {
    secs: i64,
    nanos: u32,
}

/// Full test runs readable on this machine, keyed by revision.
/// CHECK: `testing::delivery::durable_relative` is `pub`; run.json fields
/// `revision`, `mode`, `passed`, `complete`, `outcomes[].name/state`.
struct GateRuns {
    /// Revision -> its full runs: the run folder, `run.json`, and when that
    /// file was written on this machine (the record holds no time of its
    /// own).
    by_revision: BTreeMap<String, Vec<GateRun>>,
    /// Run folders whose `run.json` exists but cannot be read: the folder,
    /// when it was written if that can be read, and a fixed reason. Their
    /// revision is not known, so each may be the newest run of any commit.
    unread: Vec<(String, Option<WrittenTime>, String)>,
    unreadable: Option<String>,
}

/// One full run: its folder, its `run.json`, and when that file was
/// written.
type GateRun = (String, serde_json::Value, Option<WrittenTime>);

/// The most run folders read from the `CodeFlow` home.
const RUN_FOLDER_LIMIT: usize = 100_000;

impl GateRuns {
    /// The newest readable full run of `revision`, by write time (never by
    /// folder name, which is a random UUID). `Err` when any readable run of
    /// `revision` has no write time, when two runs share the latest write
    /// time and cannot be ordered, or when an unreadable run may be newer,
    /// so an older green run never stands for a newer or unordered one.
    fn newest(&self, revision: &str) -> Option<Result<&GateRun, String>> {
        let list = self.by_revision.get(revision)?;
        if list.is_empty() {
            return None;
        }
        if let Some((folder, _, None)) = list.iter().find(|(_, _, written)| written.is_none()) {
            return Some(Err(format!(
                "the run record in {folder} under the CodeFlow home has no write time, so the newest run of {revision} is not known"
            )));
        }
        let latest_time = list.iter().filter_map(|(_, _, written)| *written).max()?;
        let mut latest = list
            .iter()
            .filter(|(_, _, written)| *written == Some(latest_time));
        let run = latest.next()?;
        if let Some(other) = latest.next() {
            return Some(Err(format!(
                "two full runs of {revision} under the CodeFlow home ({} and {}) have the same write time, so the newest run is not known",
                run.0, other.0
            )));
        }
        let newer = self
            .unread
            .iter()
            .find(|(_, written, _)| match (written, run.2) {
                (Some(unread), Some(read)) => *unread >= read,
                _ => true,
            });
        Some(match newer {
            Some((folder, _, why)) => Err(format!(
                "the run record in {folder} under the CodeFlow home cannot be read ({why}) and may be newer than run {}",
                run.0
            )),
            None => Ok(run),
        })
    }
}

/// The write time `metadata` says its file has, since the UNIX epoch.
fn written_at(metadata: &std::fs::Metadata) -> Option<WrittenTime> {
    let age = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let secs = i64::try_from(age.as_secs()).ok()?;
    Some(WrittenTime {
        secs,
        nanos: age.subsec_nanos(),
    })
}

/// The folder under `home` that holds this repository's durable full runs,
/// as `codeflow test` writes it. CHECK: `testing::delivery` is private to
/// `testing` today; it becomes `pub(crate) mod delivery`.
#[must_use]
pub fn gate_runs_dir(repo_root: &Path, home: &Path) -> PathBuf {
    home.join(crate::testing::delivery::durable_relative(repo_root))
}

/// The full runs under `home`, read inside it: no part of a path is
/// followed through a link (`crate::contained`) and no file is read past
/// [`super::FILE_LIMIT`].
fn gate_runs(repo_root: &Path, home: Option<&Path>) -> GateRuns {
    let mut runs = GateRuns {
        by_revision: BTreeMap::new(),
        unread: Vec::new(),
        unreadable: None,
    };
    let Some(home) = home else {
        runs.unreadable = Some("no CodeFlow home on this machine".to_string());
        return runs;
    };
    let relative = crate::testing::delivery::durable_relative(repo_root);
    // Only a folder that does not exist means no runs yet. Any other
    // failure, of the folder or of one entry, is named, so a test result
    // that cannot be read never reads as no test. A reason gives the kind
    // of the error only, never a path.
    let names = match crate::contained::Tree::open(home)
        .and_then(|tree| Ok((tree.entries(&relative, RUN_FOLDER_LIMIT)?, tree)))
    {
        Ok(found) => found,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return runs,
        Err(error) => {
            runs.unreadable = Some(format!(
                "the folder of test runs under the CodeFlow home cannot be read ({:?}), or holds more than {RUN_FOLDER_LIMIT} runs",
                error.kind()
            ));
            return runs;
        }
    };
    let (mut names, tree) = names;
    names.sort();
    for name in names {
        let Some(folder) = name.to_str().map(str::to_string) else {
            runs.unread.push((
                "a run folder".to_string(),
                None,
                "a name that is not UTF-8".to_string(),
            ));
            continue;
        };
        let file = format!("{relative}/{folder}/run.json");
        // The time of a record comes from the opened file itself, also when
        // its read then fails, so an old damaged run does not hold a newer
        // green one at unknown. Only a record that cannot be opened, or
        // whose time cannot be read, has none: it may be the newest run of
        // any commit. The folder's time is never the record's.
        let (opened_time, read) = match tree.open_regular(&file) {
            Ok(mut opened) => (
                opened.metadata().ok().as_ref().and_then(written_at),
                crate::nofollow::read_at_most(&mut opened, super::FILE_LIMIT),
            ),
            Err(error) => (None, Err(error)),
        };
        let (bytes, written) = match read {
            Ok(bytes) => (bytes, opened_time),
            // A run folder without a record yet, or an entry that is no
            // folder at all: no run.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                runs.unread.push((
                    folder,
                    opened_time,
                    format!(
                        "{:?}: a link, not a regular file, larger than {} bytes, or unreadable",
                        error.kind(),
                        super::FILE_LIMIT
                    ),
                ));
                continue;
            }
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            runs.unread
                .push((folder, written, "the record is not valid JSON".to_string()));
            continue;
        };
        // Only a record that names another mode is not a full run; one that
        // names none, or not as text, is damaged.
        match value["mode"].as_str() {
            Some("full") => {}
            Some(_) => continue,
            None => {
                runs.unread
                    .push((folder, written, "the record names no mode".to_string()));
                continue;
            }
        }
        match value["revision"].as_str() {
            Some(revision) => runs
                .by_revision
                .entry(revision.to_string())
                .or_default()
                .push((folder, value.clone(), written)),
            None => runs
                .unread
                .push((folder, written, "the record names no revision".to_string())),
        }
    }
    // A commit with no readable run may have one among the unread.
    if let Some((folder, _, why)) = runs.unread.first() {
        runs.unreadable = Some(format!(
            "{} run record(s) under the CodeFlow home cannot be read, first {folder} ({why})",
            runs.unread.len()
        ));
    }
    runs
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

/// The time a review in the record was given: the committer time of the
/// commit that first wrote it. `own` is the branch's own commits, newest
/// first; the scan goes back while the record names `reviewed` and keeps
/// the oldest such commit, so a later code change does not move the time.
/// A review that only `main`'s record names has no branch commit: `None`.
fn record_review_time(
    repo: &Repository,
    own: &[String],
    record: &str,
    reviewed: &str,
) -> Option<String> {
    let mut oldest = None;
    for commit in own {
        // Under the size limit, from the repository already open. A record
        // that cannot be read could hold the review, so the time is not
        // known: a later commit never stands in for it.
        let oid = Oid::from_str(commit).ok()?;
        let text = record_text_at(repo, oid, record).ok()?;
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

/// The result a run gives for its commit. A run in a working tree with
/// uncommitted changes tested something else, so it never passes for it.
fn run_result(value: &serde_json::Value) -> TestResult {
    let whole = value["complete"] == true && value["clean"] == true;
    match (value["passed"].as_bool(), whole) {
        (Some(true), true) => TestResult::Passed,
        (Some(false), _) => TestResult::Failed,
        _ => TestResult::Incomplete,
    }
}

/// Whether each target passed in the full run `run` of its commit. `Err`
/// when the run was not made in a clean working tree.
fn target_results(run: &str, value: &serde_json::Value) -> Result<BTreeMap<String, bool>, String> {
    if value["clean"] != true {
        return Err(format!(
            "run {run} was not made in a clean working tree, so it proves nothing about main"
        ));
    }
    Ok(value["outcomes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| Some((o["name"].as_str()?.to_string(), o["state"] == "passed")))
        .collect())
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
    pub blocker: Option<String>,
    pub source: String,
    /// `(full ref, short branch name, head)`.
    pub head: Result<Option<(String, String, Oid)>, String>,
    /// The first line of the message of the branch head commit.
    pub subject: Option<String>,
    /// The record's Closeout text (`record_text::closeout_text`).
    pub closeout: Option<String>,
    /// See `state::TaskFacts::head_equivalents`.
    pub head_equivalents: Vec<String>,
    pub own_commits: bool,
    pub record_at_head: Option<RecordStatus>,
    /// The reviewed commit the record names.
    pub reviewed: Option<String>,
    /// The approval in force: the record's, the host's, or a disagreement.
    pub approval: Result<Option<Approval>, String>,
    pub full_test: Option<TestRun>,
    /// Why the full test is not known, when no run counts and a source that
    /// could give one does not count or cannot be read: the source, then
    /// the reason (online: no named full test check; offline: the folder of
    /// test runs cannot be read).
    pub full_test_unknown: Option<(TestSource, String)>,
    pub lookup: Lookup,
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

    /// The facts the rules read; `as_of` is the time evidence ages against.
    #[must_use]
    pub fn facts(&self, as_of: Option<i64>) -> TaskFacts {
        let time_of = |time: &Fact<String>| time.value.as_deref().and_then(super::utc_second_secs);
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
            approved: self
                .approval
                .clone()
                .map(|a| a.map(|approval| approval.commit)),
            approved_at: match &self.approval {
                Ok(Some(approval)) => time_of(&approval.time),
                _ => None,
            },
            as_of,
            full_test: match (&self.full_test, &self.full_test_unknown) {
                (None, Some((_, why))) => Err(why.clone()),
                (run, _) => Ok(run.as_ref().map(|run| FullTest {
                    commit: run.commit.clone(),
                    passed: run.result == TestResult::Passed,
                    at: time_of(&run.time),
                })),
            },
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
    /// The task and epic records the goal is checked against, as
    /// `codeflow goal check` reads them.
    pub goal_records: Result<super::goal::Records, String>,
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
    let main_at_start = main.as_ref().map(|(name, tip, _)| (name.clone(), *tip));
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
    // others. An error names the file by its path in the repository.
    let pm = repo_root.join("project-management");
    // A path from the tree of a named commit is already relative.
    // Joined with `/` on every system, as the contained walk reads it. A
    // name that is not UTF-8 is shown, and its file is named as damaged
    // before any read, so it is never read through another file's name.
    let relative = |path: &Path| super::checkout_relative(repo_root, path);
    let shown = |path: &Path| relative(path).unwrap_or_else(|shown| shown);
    let mut damaged = Vec::new();
    let mut task_records = Vec::new();
    let mut epics = Vec::new();
    let goal_records;
    if let Some(commit) = named {
        let (task_texts, epic_texts) = records_at(&repo, commit)?;
        goal_records = Ok(super::goal::Records::from_texts(&task_texts, &epic_texts));
        for (path, text) in task_texts {
            let parsed = text.and_then(|text| {
                crate::workgraph::store::MarkdownStore::parse_task_text(&path, &text)
                    .map_err(|error| damaged_reason(&path, &error))
            });
            match parsed {
                Ok(found) => task_records.push((PathBuf::from(path), found)),
                Err(error) => damaged.push(DamagedRecord { path, error }),
            }
        }
        for (path, text) in epic_texts {
            let parsed = text.and_then(|text| {
                crate::workgraph::store::MarkdownStore::parse_epic_text(&path, &text)
                    .map_err(|error| damaged_reason(&path, &error))
            });
            match parsed {
                Ok((epic, body)) => epics.push((PathBuf::from(path), epic, body)),
                Err(error) => damaged.push(DamagedRecord { path, error }),
            }
        }
    } else {
        use crate::workgraph::layout;
        use crate::workgraph::store::MarkdownStore;
        goal_records = super::goal::Records::read(repo_root);
        // A list that cannot be read, or a records folder that is a link,
        // is named as damaged: it may hide records, so it never reads as
        // an empty list.
        if layout::records_folder_is_linked(&pm) {
            damaged.push(DamagedRecord {
                path: "project-management".to_string(),
                error: "project-management or one of its folders is a symbolic link or \
                        junction, or cannot be read; CodeFlow never reads records through one"
                    .to_string(),
            });
        } else {
            match layout::task_record_files(&pm) {
                Ok(paths) => {
                    for path in paths {
                        let shown = match relative(&path) {
                            Ok(shown) => shown,
                            Err(shown) => {
                                damaged.push(DamagedRecord {
                                    path: shown,
                                    error: super::NAME_NOT_UTF8.to_string(),
                                });
                                continue;
                            }
                        };
                        match MarkdownStore::read_task_file(repo_root, &shown) {
                            Ok(found) => task_records.push((path, found)),
                            Err(error) => damaged.push(DamagedRecord {
                                error: damaged_reason(&shown, &error),
                                path: shown,
                            }),
                        }
                    }
                }
                Err(error) => damaged.push(unread_list("project-management/tasks", &error)),
            }
            match layout::epic_record_files(&pm) {
                Ok(paths) => {
                    for path in paths {
                        let shown = match relative(&path) {
                            Ok(shown) => shown,
                            Err(shown) => {
                                damaged.push(DamagedRecord {
                                    path: shown,
                                    error: super::NAME_NOT_UTF8.to_string(),
                                });
                                continue;
                            }
                        };
                        match MarkdownStore::read_epic_file(repo_root, &shown) {
                            Ok((epic, body)) => epics.push((path, epic, body)),
                            Err(error) => damaged.push(DamagedRecord {
                                error: damaged_reason(&shown, &error),
                                path: shown,
                            }),
                        }
                    }
                }
                Err(error) => damaged.push(unread_list("project-management/epics", &error)),
            }
            // The lists leave out a link; it is named, so it hides nothing.
            match layout::linked_record_entries(&pm) {
                Ok(paths) => damaged.extend(paths.iter().map(|path| {
                    DamagedRecord {
                        path: shown(path),
                        error: "a symbolic link or junction; CodeFlow never reads records \
                            through one"
                            .to_string(),
                    }
                })),
                Err(error) => damaged.push(unread_list("project-management", &error)),
            }
        }
    }
    damaged.sort_by(|a, b| a.path.cmp(&b.path));
    epics.sort_by(|a, b| super::id_order(&a.1.id).cmp(&super::id_order(&b.1.id)));

    // A backlog that cannot be read is named as the reason, never taken as
    // a backlog with no entries.
    let (readiness, readiness_unread) = if readiness_unread.is_some() {
        (None, readiness_unread)
    } else {
        match crate::workgraph::readiness::backlog(repo_root) {
            Ok(backlog) => (Some(backlog), None),
            // Fixed words: the reader's message can hold a path or a
            // value of a record. A partial clone is named as the reason,
            // in words of its own, since nothing there is damaged.
            Err(error) if error.starts_with("this is a partial clone") => (
                None,
                Some(
                    "readiness cannot be read: this is a partial clone, so objects may be missing here"
                        .to_string(),
                ),
            ),
            Err(_) => (
                None,
                Some(
                    "readiness cannot be read: a record or the history it reads is damaged or unreadable"
                        .to_string(),
                ),
            ),
        }
    };
    let suffix = if dirty { "+uncommitted" } else { "" };

    let mut tasks = BTreeMap::new();
    for (path, (task, body)) in task_records {
        let id = task.id.clone();
        // Read above by this name, so it is UTF-8; a record from the tree of
        // a named commit is already relative.
        let rel = shown(&path);
        let head = branch_head(branches.get(&id));
        let head_oid = head.as_ref().ok().cloned().flatten().map(|(_, _, oid)| oid);
        let own_commits = match (head_oid, &index) {
            (Some(oid), Some(index)) => !index.on_first_parent(oid),
            _ => false,
        };
        // The record at the branch head, for `needs_review` and approval.
        let at_head = head_oid.and_then(|oid| record_text_at(&repo, oid, &rel).ok().flatten());
        // A review at the head that does not approve is the answer; the
        // record of the checkout never replaces it.
        let reviewed = match at_head.as_deref() {
            Some(text) if holds_refusal(text) => None,
            text => text.and_then(reviewed_of).or_else(|| reviewed_of(&body)),
        };
        // A landing is found by the reviewed commit that the record on the
        // commit of main read names, never by what a branch says.
        let lookup = match (&index, &main) {
            (Some(index), Some((_, tip, _))) => match record_text_at(&repo, *tip, &rel) {
                Ok(on_main) => {
                    let reviewed_on_main = on_main
                        .as_deref()
                        .and_then(reviewed_of)
                        .and_then(|s| Oid::from_str(&s).ok());
                    index.lookup(&repo, &id, head_oid, reviewed_on_main)
                }
                Err(why) => Lookup::Unknown(why),
            },
            _ => Lookup::Unknown("no main branch here".to_string()),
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
        // A run whose record cannot be read and may be newer leaves the
        // test unknown, never an older green run.
        let found = own.as_ref().and_then(|own| {
            own.iter().find_map(|commit| {
                runs.newest(&commit.to_string()).map(|newest| {
                    newest.map(|(run, value, written)| TestRun {
                        commit: commit.to_string(),
                        kind: TestKind::LocalFull,
                        result: run_result(value),
                        run: run.clone(),
                        time: match written {
                            Some(time) => known(
                                secs(time.secs),
                                &format!("run:{run}"),
                                Visibility::ThisMachine,
                            ),
                            None => missing(
                                ReasonKey::NoTime,
                                "the time the run record was written cannot be read",
                                Some(&format!("run:{run}")),
                                Some(Visibility::ThisMachine),
                            ),
                        },
                    })
                })
            })
        });
        let (full_test, full_test_unknown) = match found {
            Some(Ok(run)) => (Some(run), None),
            Some(Err(why)) => (None, Some((TestSource::GateRuns, why))),
            // Runs that cannot be read leave the test unknown, never absent.
            None => (
                None,
                runs.unreadable
                    .clone()
                    .map(|why| (TestSource::GateRuns, why)),
            ),
        };
        let review_time = match (&own, reviewed.as_deref()) {
            (Some(own), Some(commit)) => {
                let own: Vec<String> = own.iter().map(Oid::to_string).collect();
                record_review_time(&repo, &own, &rel, commit)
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
        let subject = match &head {
            Ok(Some((_, _, oid))) => repo
                .find_commit(*oid)
                .ok()
                .and_then(|commit| commit.summary().ok().flatten().map(str::to_string)),
            _ => None,
        };
        let input = TaskInput {
            subject,
            closeout: crate::workgraph::record_text::closeout_text(&body),
            id: id.clone(),
            title: task.title.clone(),
            epic: task.epic_id.clone(),
            depends_on: task.depends_on.clone(),
            record,
            record_word: word.to_string(),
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
            full_test_unknown,
            full_test,
            lookup,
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
            .newest(&tip.to_string())
            .ok_or_else(|| {
                format!("no full test run of main at {tip} under the CodeFlow home on this machine")
            })
            .and_then(|newest| newest)
            .and_then(|(run, value, _)| target_results(run, value)),
        None => Err("no main branch here".to_string()),
    };

    // A board read while HEAD or main moved mixes two versions, so it is
    // refused whole; the next run reads one version.
    let head_now = repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id().to_string())
        .ok();
    let main_now = main_ref(&repo).map(|(name, tip, _)| (name, tip));
    if head_now.as_deref() != Some(checkout_sha.as_str()) || main_now != main_at_start {
        return Err(
            "HEAD or main moved while the board was read; run the export again".to_string(),
        );
    }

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
        goal_records,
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
        if super::utc_second_secs(as_of).is_none() {
            return Err(format!(
                "--as-of {as_of}: give a UTC time that exists as YYYY-MM-DDTHH:MM:SSZ, such as 2026-12-26T14:00:00Z"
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
    // The texts may go out word for word, but never a path in a person's
    // folder or anything the secret check refuses.
    let mut left_out = Vec::new();
    let mut shareable = |name: &str, text: &Option<String>| {
        text.as_deref().map(|text| {
            let (shown, cut) = super::shareable_text(text);
            if cut {
                left_out.push(name.to_string());
            }
            shown
        })
    };
    let subject = shareable("subject", &input.subject);
    let closeout = shareable("closeout", &input.closeout);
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
        // Records carry no priority since TSK-1838; the order of work comes
        // from need, so the board names the fact as missing.
        priority: missing(
            ReasonKey::NoRecordPriority,
            "no priority in the record",
            Some(source),
            Some(Visibility::Repository),
        ),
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
            subject: match (&input.head, subject) {
                // Seen where its branch is seen, as `branch_head`.
                (Ok(Some((name, _, _))), Some(subject)) => known(
                    subject,
                    "git",
                    if name.starts_with("refs/remotes/") {
                        Visibility::Host
                    } else {
                        Visibility::ThisMachine
                    },
                ),
                (Ok(Some((_, _, oid))), None) => missing(
                    ReasonKey::NoBranch,
                    format!("the branch head commit {oid} cannot be read"),
                    Some("git"),
                    None,
                ),
                (Ok(None), _) => missing(
                    ReasonKey::NoBranch,
                    format!("no local or remote-tracking branch carries {id}"),
                    Some("git"),
                    None,
                ),
                (Err(why), _) => {
                    missing(ReasonKey::BranchesDisagree, why.clone(), Some("git"), None)
                }
            },
            closeout: match closeout {
                Some(text) => known(text, source, Visibility::Repository),
                None => missing(
                    ReasonKey::NoCloseout,
                    "the record has no text under its Closeout heading",
                    Some(source),
                    Some(Visibility::Repository),
                ),
            },
            left_out,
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
                Lookup::NotProven { key, detail } => missing(
                    *key,
                    detail.clone(),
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
                None if input.full_test_unknown.is_some() => {
                    let (source, why) = input.full_test_unknown.clone().unwrap_or_default();
                    let (name, seen) = match source {
                        TestSource::GateRuns => ("gate-runs", Visibility::ThisMachine),
                        TestSource::Host => ("host", Visibility::Host),
                    };
                    missing(ReasonKey::NoFullTest, why, Some(name), Some(seen))
                }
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
            Lookup::NotProven { key, detail } => Calculated {
                value: OnMainValue::NotFound,
                reasons: vec![reason(*key, detail.clone())],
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
        goal_records,
    } = gathered;

    // The time evidence ages against, and the goal judges count ages by:
    // `--as-of`, else the time of the look at the host, else the committer
    // time of the commit read.
    let as_of = options.as_of.clone().unwrap_or_else(|| {
        host.as_ref()
            .and_then(|applied| applied.read.as_ref())
            .map_or_else(|| commit_time.clone(), |read| read.read_at.clone())
    });
    let as_of_secs = super::utc_second_secs(&as_of);
    let mut facts = Facts {
        main_tests,
        releases: release_tags(&repo, index.as_ref()),
        unread_tasks: unread_tasks(&damaged),
        ..Facts::default()
    };
    for input in tasks.values() {
        facts
            .tasks
            .insert(input.id.clone(), input.facts(as_of_secs));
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
            let epic_state = state::epic_state(&epic.id, &ids, &facts);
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
                // Records carry no priority since TSK-1838.
                priority: missing(
                    ReasonKey::NoRecordPriority,
                    "no priority in the record",
                    Some(&source),
                    Some(Visibility::Repository),
                ),
                target_date: not_supported(),
                tasks: ids,
                state: epic_state,
            }
        })
        .collect();

    // The goal, read from main by the goal-record session's `goal::view`.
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
        &goal_records,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_runs_newest_orders_by_write_time_and_refuses_missing_or_tied_times() {
        let rev = "a".repeat(40);
        let mk = |passed: bool| {
            serde_json::json!({
                "mode": "full",
                "revision": rev,
                "passed": passed,
                "complete": true,
                "clean": true,
                "outcomes": [],
            })
        };
        let t = |secs: i64| Some(WrittenTime { secs, nanos: 0 });

        // Newer failed run in an earlier-sorting folder beats older green run.
        let mut runs = GateRuns {
            by_revision: BTreeMap::from([(
                rev.clone(),
                vec![
                    ("0000-new-red".into(), mk(false), t(200)),
                    ("ffff-old-green".into(), mk(true), t(100)),
                ],
            )]),
            unread: Vec::new(),
            unreadable: None,
        };
        let picked = runs.newest(&rev).unwrap().unwrap();
        assert_eq!(picked.0, "0000-new-red");
        assert_eq!(picked.1["passed"], false);

        // Two older runs tied, one strictly newer run: the strictly newer wins.
        runs.by_revision
            .get_mut(&rev)
            .unwrap()
            .push(("aaaa-older-tie".into(), mk(true), t(100)));
        let picked = runs.newest(&rev).unwrap().unwrap();
        assert_eq!(picked.0, "0000-new-red");

        // Two runs sharing the latest write time cannot be ordered: unknown.
        runs.by_revision
            .get_mut(&rev)
            .unwrap()
            .push(("bbbb-tie-green".into(), mk(true), t(200)));
        let err = runs.newest(&rev).unwrap().unwrap_err();
        assert!(err.contains("same write time"), "{err}");

        // Any readable run without a write time makes the newest unknown.
        let missing_time = GateRuns {
            by_revision: BTreeMap::from([(
                rev.clone(),
                vec![
                    ("0000-no-time".into(), mk(false), None),
                    ("ffff-with-time".into(), mk(true), t(200)),
                ],
            )]),
            unread: Vec::new(),
            unreadable: None,
        };
        let err = missing_time.newest(&rev).unwrap().unwrap_err();
        assert!(err.contains("no write time"), "{err}");

        let single_missing = GateRuns {
            by_revision: BTreeMap::from([(
                rev.clone(),
                vec![("0000-no-time".into(), mk(true), None)],
            )]),
            unread: Vec::new(),
            unreadable: None,
        };
        let err = single_missing.newest(&rev).unwrap().unwrap_err();
        assert!(err.contains("no write time"), "{err}");
    }

    #[test]
    fn a_run_with_uncommitted_changes_proves_no_target_on_main() {
        let run = |clean: bool| {
            serde_json::json!({
                "clean": clean, "outcomes": [{"name": "unit", "state": "passed"}],
            })
        };
        assert!(target_results("run-1", &run(true)).unwrap()["unit"]);
        assert!(target_results("run-1", &run(false)).is_err());
        let unnamed = serde_json::json!({"outcomes": []});
        assert!(target_results("run-1", &unnamed).is_err());
    }

    #[test]
    fn a_status_is_trimmed_of_spaces_and_tabs_only() {
        let record = |value: &str| format!("---\nid: TSK-1\nstatus:{value}\n---\nbody\n");
        assert_eq!(
            status_of(&record(" complete \t# done")),
            Some(RecordStatus::Complete)
        );
        // The record reader refuses a status padded with a no-break space,
        // so the board reads no status at the head either.
        assert_eq!(status_of(&record(" complete\u{a0}")), None);
    }

    #[test]
    fn a_task_branch_whose_name_is_not_utf8_is_still_found() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let signature = git2::Signature::now("Board", "board@example.invalid").unwrap();
        let tree = repo
            .find_tree(repo.index().unwrap().write_tree().unwrap())
            .unwrap();
        let commit = repo
            .commit(None, &signature, &signature, "start", &tree, &[])
            .unwrap();
        // A ref name is bytes: packed-refs holds one that is not UTF-8 on
        // every file system.
        let mut packed = format!("{commit} refs/heads/task/TSK-12-caf").into_bytes();
        packed.extend_from_slice(b"\xe9\n");
        std::fs::write(dir.path().join(".git/packed-refs"), packed).unwrap();
        let found = task_branches(&repo);
        let heads = found.get("TSK-12").expect("the branch of TSK-12 is found");
        assert_eq!(
            heads,
            &vec![(
                "refs/heads/task/TSK-12-caf\\xe9".to_string(),
                "task/TSK-12-caf\\xe9".to_string(),
                commit
            )]
        );
    }
}
