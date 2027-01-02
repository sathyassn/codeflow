//! A task's record follows its work (TSK-1859).
//!
//! `CodeFlow` closes a task by itself only when its record says it is
//! finished (one filled acceptance block and no open line), the reviewed
//! commit that block names is on the default branch and is the task's own
//! work, and the reviewed work is still there. A complete task whose record says work goes on opens
//! again, and on the default branch an epic closes when its last task
//! closes and `epic status` accepts the close. Every other task with work
//! that names it gets one line: close it or write what is open. Nothing is
//! ever refused for a wrong state; `codeflow validate` reports it as a
//! note, and `codeflow work settle --write` writes what can be written.
//! The landing hooks only name records; they write and stage nothing.
//!
//! A task is named by exactly these, and by nothing else:
//!
//! - `(TSK-NNN)` in a commit subject, in brackets;
//! - a `Task:`, `Tasks:` or `Refs:` line in a commit body;
//! - a branch merged into the line, read from the merge commit's subject.
//!
//! A naming counts only when the commit that carries it changes a file
//! outside `project-management/` against its first parent. History is read
//! once per branch, messages and top-level trees only, never a diff per
//! record.
//!
//! What the reading cannot see: work whose names never carry its task, a
//! plain mention in text (by design), and whether the criteria are really
//! met beyond what the acceptance block records. A shallow history is "not
//! known", never clean.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use git2::{Oid, Repository};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::history;
use super::work_start::{record_kind_for_tree_path, records_from_tree, Record, RecordKind};

/// The one command that writes every state this reading finds wrong.
pub const SETTLE_COMMAND: &str = "codeflow work settle --write";

/// The folder whose changes are records and planning, never work.
const RECORDS_DIR: &str = "project-management";

/// The Closeout item the program writes when it closes a record:
/// `- landed: <commit> on <target>, <day>`.
const LANDED_ITEM: &str = "- landed: ";

/// How a task was named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NamedBy {
    /// `(TSK-NNN)` in a commit subject.
    Subject,
    /// A `Task:`, `Tasks:` or `Refs:` line in a commit body.
    BodyLine,
    /// A branch merged into the line, from the merge commit's subject.
    MergedBranch,
}

/// One piece of evidence that a task's work is merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proof {
    /// The commit that carries the name.
    pub commit: String,
    /// The day of that commit, `YYYY-MM-DD` in the committer's time zone.
    pub day: String,
    /// That commit's subject.
    pub subject: String,
    /// The pull request number the subject gives, when it gives one.
    pub pull_request: Option<u64>,
    /// The merged branch, when a merge subject names one.
    pub branch: Option<String>,
    /// How the task was named.
    pub named_by: NamedBy,
}

/// What a record's Closeout says stays open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenLine {
    /// No open line.
    Absent,
    /// A valid open line: its criterion ids and its reason.
    Valid {
        /// The criteria that stay open, as written.
        criteria: Vec<String>,
        /// The reason after the second colon.
        reason: String,
    },
    /// An open line that cannot be accepted, and why.
    Invalid(String),
}

/// Read the open lines of a record's `## Closeout`: `- open: AC-2, AC-5:
/// <why>` or one `Open: AC-n: <why>` line per criterion, the word in any
/// case, with or without the list mark. Every id must be a criterion of the
/// record, and each line needs at least one id and a reason. Several lines
/// join: their criteria in order without repeats, and their reasons.
#[must_use]
pub fn open_line(text: &str) -> OpenLine {
    let Some(lines) = super::record_text::section_lines(text, "## Closeout") else {
        return OpenLine::Absent;
    };
    let known: BTreeSet<String> = super::record_text::parse_criteria(text)
        .items
        .into_iter()
        .map(|item| item.id)
        .collect();
    let mut criteria: Vec<String> = Vec::new();
    let mut reasons: Vec<String> = Vec::new();
    for line in &lines {
        let trimmed = line.trim_matches([' ', '\t', '\r']);
        let unmarked = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed)
            .trim_start_matches([' ', '\t']);
        let Some(head) = unmarked.get(..5) else {
            continue;
        };
        if !head.eq_ignore_ascii_case("open:") {
            continue;
        }
        match one_open_line(&unmarked[5..], &known) {
            Ok((ids, reason)) => {
                for id in ids {
                    if !criteria.contains(&id) {
                        criteria.push(id);
                    }
                }
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
            Err(problem) => return OpenLine::Invalid(problem),
        }
    }
    if criteria.is_empty() {
        return OpenLine::Absent;
    }
    OpenLine::Valid {
        criteria,
        reason: reasons.join("; "),
    }
}

/// One open line after its `open:` word: its criterion ids and its reason,
/// or why the line cannot be accepted.
fn one_open_line(rest: &str, known: &BTreeSet<String>) -> Result<(Vec<String>, String), String> {
    let no_reason = || "the open line gives no reason; write `- open: AC-n: <why>`".to_string();
    let (ids, reason) = rest.split_once(':').ok_or_else(no_reason)?;
    let reason = reason.trim_matches([' ', '\t', '\r']);
    if reason.is_empty() {
        return Err(no_reason());
    }
    let criteria: Vec<String> = ids
        .split(',')
        .map(|id| id.trim_matches([' ', '\t']))
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    if criteria.is_empty() {
        return Err("the open line names no criterion".to_string());
    }
    for id in &criteria {
        let shaped = id
            .strip_prefix("AC-")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !shaped || !known.contains(id) {
            return Err(format!(
                "the open line names {id}, which is not a criterion of the record"
            ));
        }
    }
    Ok((criteria, reason.to_string()))
}

// ---------------------------------------------------------------------------
// Names in text.

/// The id at the start of `text`, `TSK-NNN`, `TSK-NNN-NNN` or `EPC-NNN`
/// (three digits or more), with its length; `None` when there is none.
fn id_at(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let prefix = if text.starts_with("TSK-") {
        "TSK-"
    } else if text.starts_with("EPC-") {
        "EPC-"
    } else {
        return None;
    };
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let first = digits(4);
    if first < 3 {
        return None;
    }
    let mut end = 4 + first;
    // A legacy task id `TSK-NNN-NNN`: a second run of digits that ends the
    // token.
    if prefix == "TSK-" && bytes.get(end) == Some(&b'-') {
        let second = digits(end + 1);
        let after = end + 1 + second;
        if second >= 3 && !bytes.get(after).is_some_and(u8::is_ascii_alphanumeric) {
            end = after;
        }
    }
    Some((text[..end].to_string(), end))
}

/// Every id in `text`, each starting at a word boundary.
#[must_use]
pub fn ids_in(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut index = 0;
    while index < text.len() {
        let boundary = index == 0 || !text.as_bytes()[index - 1].is_ascii_alphanumeric();
        if boundary && text.is_char_boundary(index) {
            if let Some((id, len)) = id_at(&text[index..]) {
                ids.push(id);
                index += len;
                continue;
            }
        }
        index += 1;
    }
    ids
}

/// The ids a subject names in brackets: `(TSK-12)` or `(TSK-12, TSK-13)`.
/// A plain mention names nothing.
#[must_use]
pub fn subject_ids(subject: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = subject;
    while let Some(open) = rest.find('(') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(')') else { break };
        let inside = &after[..close];
        let parts: Vec<&str> = inside
            .split(',')
            .map(|part| part.trim_matches([' ', '\t']))
            .collect();
        let all_ids = parts
            .iter()
            .all(|part| id_at(part).is_some_and(|(id, len)| len == part.len() && !id.is_empty()));
        if all_ids {
            out.extend(parts.iter().map(|part| (*part).to_string()));
        }
        rest = &after[close + 1..];
    }
    out
}

/// The ids of the `Task:`, `Tasks:` and `Refs:` lines of a text, the key in
/// any case.
#[must_use]
pub fn line_ids(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let line = line
            .trim_matches([' ', '\t', '\r'])
            .trim_start_matches(['-', '*'])
            .trim_start_matches([' ', '\t']);
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim_matches([' ', '\t']);
        if ["task", "tasks", "refs"]
            .iter()
            .any(|known| key.eq_ignore_ascii_case(known))
        {
            out.extend(ids_in(value));
        }
    }
    out
}

/// The branch a merge commit's subject merges, from the forms GitHub and
/// git write: `Merge pull request #N from owner/<branch>`, `Merge branch
/// '<branch>'` and `Merge remote-tracking branch 'origin/<branch>'`.
#[must_use]
pub fn merged_branch(subject: &str) -> Option<String> {
    if let Some(rest) = subject.strip_prefix("Merge pull request #") {
        let (_, from) = rest.split_once(" from ")?;
        let from = from.split([' ', '\t', '\r']).next()?;
        let (_, branch) = from.split_once('/')?;
        return Some(branch.to_string());
    }
    for prefix in ["Merge remote-tracking branch '", "Merge branch '"] {
        if let Some(rest) = subject.strip_prefix(prefix) {
            let (branch, _) = rest.split_once('\'')?;
            let branch = branch.strip_prefix("origin/").unwrap_or(branch);
            return Some(branch.to_string());
        }
    }
    None
}

/// The pull request number a subject gives: `Merge pull request #N` or a
/// trailing `(#N)` of a squash merge.
#[must_use]
pub fn pull_request(subject: &str) -> Option<u64> {
    if let Some(rest) = subject.strip_prefix("Merge pull request #") {
        return rest.split([' ', '\t']).next()?.parse().ok();
    }
    let trimmed = subject.trim_end_matches([' ', '\t', '\r']);
    let inner = trimmed.strip_suffix(')')?;
    let start = inner.rfind("(#")?;
    inner[start + 2..].parse().ok()
}

/// The commit a revert takes back: a subject starting `Revert "` and a body
/// line `This reverts commit <sha>`.
#[must_use]
pub fn reverted(message: &str) -> Option<Oid> {
    if !message.starts_with("Revert \"") {
        return None;
    }
    let at = message.find("This reverts commit ")?;
    let sha: String = message[at + "This reverts commit ".len()..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    if sha.len() != 40 {
        return None;
    }
    let mut bytes = [0u8; 20];
    for (at, pair) in sha.as_bytes().chunks(2).enumerate() {
        let high = char::from(pair[0]).to_digit(16)?;
        let low = char::from(pair[1]).to_digit(16)?;
        bytes[at] = u8::try_from(high * 16 + low).ok()?;
    }
    Oid::from_bytes(&bytes).ok()
}

/// A commit message's first line.
fn subject_of(message: &str) -> &str {
    message
        .split('\n')
        .next()
        .unwrap_or_default()
        .trim_end_matches('\r')
}

/// A message's bytes as text in which every ASCII byte keeps its place and
/// every other byte reads as `?`. Ids and the merge and revert forms are
/// ASCII, so they are found exactly in a message of any encoding; the text
/// is shown to a person, never compared as a name.
fn ascii_view(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| {
            if byte.is_ascii() {
                char::from(*byte)
            } else {
                '?'
            }
        })
        .collect()
}

/// Whether a commit message explicitly names another task (`TSK-...`) and
/// not `task_id`, using the same `commit_names` rule that `work_base` uses.
/// Non-task ids (such as epics) never stop at a task commit.
pub(crate) fn commit_names_another_task(message_bytes: &[u8], task_id: &str) -> bool {
    if !task_id.starts_with("TSK-") {
        return false;
    }
    let names = commit_names(&ascii_view(message_bytes));
    !names.is_empty()
        && names.iter().any(|(id, _, _)| id.starts_with("TSK-"))
        && !names.iter().any(|(id, _, _)| id == task_id)
}

/// The ids a commit message names, each with how; a revert names nothing.
fn commit_names(message: &str) -> Vec<(String, NamedBy, Option<String>)> {
    if reverted(message).is_some() {
        return Vec::new();
    }
    let subject = subject_of(message);
    let body = message.split_once('\n').map_or("", |(_, body)| body);
    let mut out = Vec::new();
    for id in subject_ids(subject) {
        out.push((id, NamedBy::Subject, None));
    }
    for id in line_ids(body) {
        out.push((id, NamedBy::BodyLine, None));
    }
    if let Some(branch) = merged_branch(subject) {
        for id in ids_in(&branch) {
            out.push((id, NamedBy::MergedBranch, Some(branch.clone())));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Trees.

/// Whether two trees differ at a top-level entry other than
/// `project-management`.
fn trees_differ_outside_records(tree: &git2::Tree<'_>, other: Option<&git2::Tree<'_>>) -> bool {
    let entries = |tree: &git2::Tree<'_>| -> BTreeMap<Vec<u8>, Oid> {
        tree.iter()
            .filter(|entry| entry.name_bytes() != RECORDS_DIR.as_bytes())
            .map(|entry| (entry.name_bytes().to_vec(), entry.id()))
            .collect()
    };
    let left = entries(tree);
    let right = other.map(entries).unwrap_or_default();
    left != right
}

/// Each task and epic record path in a tree, with its blob.
fn record_paths(
    repo: &Repository,
    tree: &git2::Tree<'_>,
) -> Result<Vec<(String, Oid, RecordKind)>, String> {
    let mut out = Vec::new();
    crate::git::walk_tree(repo, tree, &mut |name, entry| {
        // A record path is valid text; a name that is not UTF-8 is never one.
        let Ok(path) = name.rule_text() else {
            return crate::git::Walk::SkipTree;
        };
        if entry.kind() == Some(git2::ObjectType::Tree) {
            return if path == RECORDS_DIR || path.starts_with("project-management/") {
                crate::git::Walk::Continue
            } else {
                crate::git::Walk::SkipTree
            };
        }
        if let Some(kind) = record_kind_for_tree_path(path) {
            if matches!(kind, RecordKind::Task | RecordKind::Epic) {
                out.push((path.to_string(), entry.id(), kind));
            }
        }
        crate::git::Walk::Continue
    })
    .map_err(|e| e.to_string())?;
    Ok(out)
}

/// The text of a record blob; a record that is not UTF-8 is an error.
fn blob_text(repo: &Repository, oid: Oid) -> Result<String, String> {
    let blob = repo.find_blob(oid).map_err(|e| e.to_string())?;
    String::from_utf8(blob.content().to_vec()).map_err(|_| format!("record {oid} is not UTF-8"))
}

/// The path and text of `id`'s record among `paths`: the file named for it,
/// else the file whose front matter carries it (a renamed record).
fn record_file(
    repo: &Repository,
    paths: &[(String, Oid, RecordKind)],
    id: &str,
) -> Result<Option<(String, String)>, String> {
    let file = format!("/{id}.md");
    let named = paths.iter().filter(|(path, _, _)| path.ends_with(&file));
    let others = paths.iter().filter(|(path, _, _)| !path.ends_with(&file));
    for (path, oid, kind) in named.chain(others) {
        let text = blob_text(repo, *oid)?;
        if super::work_start::parse_record(&text, *kind).is_ok_and(|r| r.id == id) {
            return Ok(Some((path.clone(), text)));
        }
    }
    Ok(None)
}

fn task_closed(record: &Record) -> bool {
    matches!(record.status.as_str(), "complete" | "cancelled")
}

fn epic_closed(record: &Record) -> bool {
    matches!(
        record.status.as_str(),
        "complete" | "cancelled" | "archived"
    )
}

/// Resolve a named id against the records: a legacy `TSK-NNN-NNN` that no
/// record carries falls back to its `TSK-NNN` head when that one exists.
fn resolve(id: &str, records: &BTreeMap<String, Record>) -> String {
    if records.contains_key(id) {
        return id.to_string();
    }
    if let Some(rest) = id.strip_prefix("TSK-") {
        if let Some((head, _)) = rest.split_once('-') {
            let short = format!("TSK-{head}");
            if records.contains_key(&short) {
                return short;
            }
        }
    }
    id.to_string()
}

// ---------------------------------------------------------------------------
// History.

/// The evidence one history read gives: per id, the proofs, newest first.
#[derive(Default)]
struct Evidence {
    proofs: BTreeMap<String, Vec<(Oid, Proof)>>,
}

/// The day of a commit, `YYYY-MM-DD`, in its committer's time zone.
fn day_of(commit: &git2::Commit<'_>) -> String {
    let time = commit.committer().when();
    let seconds = time.seconds() + i64::from(time.offset_minutes()) * 60;
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days` (public-domain algorithm).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Read every commit `walk` yields once, and collect the names whose commit
/// changes a file outside the records. Reverts withdraw what they name; a
/// revert of a revert brings it back. A reverted merge withdraws what it
/// merged too.
fn read_history(
    repo: &Repository,
    mut walk: history::Walk<'_>,
    records: &BTreeMap<String, Record>,
) -> Result<Evidence, String> {
    let mut evidence = Evidence::default();
    // revert -> reverted
    let mut reverts: HashMap<Oid, Oid> = HashMap::new();
    for oid in walk.by_ref() {
        let oid = oid.map_err(|e| e.to_string())?;
        let commit = repo.find_commit(oid).map_err(|e| e.to_string())?;
        let message = ascii_view(commit.message_bytes());
        if let Some(target) = reverted(&message) {
            reverts.insert(oid, target);
            continue;
        }
        if !(message.contains("TSK-") || message.contains("EPC-")) {
            continue;
        }
        let names = commit_names(&message);
        if names.is_empty() {
            continue;
        }
        let parents = history::parents(repo, &commit).map_err(|e| e.to_string())?;
        let subject = subject_of(&message).to_string();
        let pr = pull_request(&subject);
        let day = day_of(&commit);
        let mut seen = BTreeSet::new();
        for (id, named_by, branch) in names {
            let id = resolve(&id, records);
            if !seen.insert(id.clone()) {
                continue;
            }
            let has_own_work = match parents.as_slice() {
                [] => super::own_work::task_head_changes_outside_records(repo, &id, oid, &[]),
                [first] => {
                    super::own_work::task_head_changes_outside_records(repo, &id, oid, &[*first])
                }
                [first, second] => super::own_work::task_head_changes_outside_records(
                    repo,
                    &id,
                    *second,
                    &[*first],
                ),
                _ => Ok(false),
            }
            .map_err(|e| e.to_string())?;
            if !has_own_work {
                continue;
            }
            evidence.proofs.entry(id).or_default().push((
                oid,
                Proof {
                    commit: oid.to_string(),
                    day: day.clone(),
                    subject: subject.clone(),
                    pull_request: pr,
                    branch,
                    named_by,
                },
            ));
        }
    }
    let withdrawn = withdrawn(repo, &reverts)?;
    if !withdrawn.is_empty() {
        for proofs in evidence.proofs.values_mut() {
            proofs.retain(|(oid, _)| !withdrawn.contains(oid));
        }
        evidence.proofs.retain(|_, proofs| !proofs.is_empty());
    }
    Ok(evidence)
}

/// The commits that stay taken back: a revert that is itself taken back
/// withdraws nothing. A taken-back merge withdraws the commits it merged.
fn withdrawn(repo: &Repository, reverts: &HashMap<Oid, Oid>) -> Result<HashSet<Oid>, String> {
    fn live(revert: Oid, reverts: &HashMap<Oid, Oid>, depth: usize) -> bool {
        // A revert is live unless a live revert takes it back.
        depth < 64
            && !reverts
                .iter()
                .any(|(other, target)| *target == revert && live(*other, reverts, depth + 1))
    }
    let mut out = HashSet::new();
    for (revert, target) in reverts {
        if !live(*revert, reverts, 0) {
            continue;
        }
        out.insert(*target);
        let commit = repo.find_commit(*target).map_err(|e| e.to_string())?;
        let parents = history::parents(repo, &commit).map_err(|e| e.to_string())?;
        if parents.len() >= 2 {
            let mut walk = history::revwalk(repo).map_err(|e| e.to_string())?;
            for parent in &parents[1..] {
                walk.push(*parent).map_err(|e| e.to_string())?;
            }
            walk.hide(parents[0]).map_err(|e| e.to_string())?;
            for oid in walk {
                out.insert(oid.map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// The listing.

/// One record the listing names.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// The task or epic id.
    pub id: String,
    /// `task` or `epic`.
    pub kind: &'static str,
    /// The record's status at the branch tip.
    pub status: String,
    /// The record's title.
    pub title: String,
    /// The record's path from the repository root.
    pub path: String,
    /// The commits that name it, newest first.
    pub proof: Vec<Proof>,
    /// For an epic, its tasks, all closed once the listing's closes are
    /// written.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
    /// The criteria the record's open lines keep open.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<String>,
    /// For a task that closes, the reviewed commit its acceptance block
    /// names and the landing commit on the branch that carries it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landed: Option<Landed>,
    /// Why the program leaves the record as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// For work merged only into a line, that line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// The record's `uid` as the listing read it, compared with the file
    /// before anything is written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

/// Where a finished task's reviewed work landed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Landed {
    /// The reviewed commit the acceptance block names.
    pub reviewed: String,
    /// The commit on the branch's first-parent line that brought it.
    pub commit: String,
    /// That commit's day.
    pub day: String,
}

/// The state of every record on one branch against its work.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    /// The branch read, as named.
    pub target: String,
    /// Its tip.
    pub tip: String,
    /// Whether the branch read is the default branch: only there does the
    /// program close anything.
    pub on_default: bool,
    /// `false` when the history could not be read to the end.
    pub known: bool,
    /// Why the answer is not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_known: Option<String>,
    /// Open tasks whose record says they are finished (one filled
    /// acceptance block, no open line) and whose reviewed work is on the
    /// default branch and still there, and open epics whose tasks are then
    /// all closed: the program closes them.
    pub to_close: Vec<Entry>,
    /// Complete tasks whose record says work goes on: the program opens
    /// them again.
    pub to_reopen: Vec<Entry>,
    /// Open tasks with work that names them on the branch, which the
    /// program does not close: one line each says why. A person closes
    /// them or writes what is open.
    pub named: Vec<Entry>,
    /// Open tasks with merged work and valid open lines: right.
    pub partly_done: Vec<Entry>,
    /// Records whose open lines cannot be read, each with the reason.
    pub undecided: Vec<Entry>,
    /// Open tasks whose work is merged into a line that has not reached
    /// the branch: right until that line lands.
    pub line_only: Vec<Entry>,
}

impl Listing {
    /// Whether every record's state matches its work.
    #[must_use]
    pub fn clean(&self) -> bool {
        self.known && self.to_close.is_empty() && self.to_reopen.is_empty() && self.named.is_empty()
    }

    fn new(target: &str, tip: Oid, on_default: bool) -> Self {
        Self {
            target: target.to_string(),
            tip: tip.to_string(),
            on_default,
            known: true,
            not_known: None,
            to_close: Vec::new(),
            to_reopen: Vec::new(),
            named: Vec::new(),
            partly_done: Vec::new(),
            undecided: Vec::new(),
            line_only: Vec::new(),
        }
    }

    fn sort(&mut self) {
        for group in [
            &mut self.to_close,
            &mut self.to_reopen,
            &mut self.named,
            &mut self.partly_done,
            &mut self.undecided,
            &mut self.line_only,
        ] {
            group.sort_by(|a, b| crate::ids::compare_ids(&a.id, &b.id));
        }
    }
}

/// The default branch's full ref, as last fetched, and its short name.
///
/// # Errors
/// Returns an error when the repository cannot be read.
pub fn default_branch(repo_root: &Path) -> Result<Option<(String, String)>, String> {
    let short = super::work_start::default_work_target(repo_root).map_err(|e| e.to_string())?;
    let full = super::work_start::default_work_target_ref(repo_root).map_err(|e| e.to_string())?;
    Ok(short.zip(full))
}

/// The commit `reference` names.
///
/// # Errors
/// Returns an error when the repository or the reference cannot be read.
pub fn tip(repo_root: &Path, reference: &str) -> Result<Oid, String> {
    let Some(repo) = crate::hooks::repo::open(repo_root)? else {
        return Err("not a git repository".to_string());
    };
    let commit = repo
        .revparse_single(reference)
        .and_then(|object| object.peel_to_commit())
        .map_err(|e| format!("cannot read {reference}: {e}"))?;
    Ok(commit.id())
}

/// List the records on `target` (a ref; the checkout when `None`) whose
/// state does not match their work. The listing closes only when what it
/// reads is the default branch, found the way `codeflow work` finds it
/// (`origin/main`, `origin/master`, `main`, `master`): its tip, or a branch
/// of that name. `None` outside a repository or on an unborn checkout.
///
/// # Errors
/// Returns an error when the repository or its records cannot be read.
pub fn list(repo_root: &Path, target: Option<&str>) -> Result<Option<Listing>, String> {
    let Some(repo) = crate::hooks::repo::open(repo_root)? else {
        return Ok(None);
    };
    let default = default_branch(repo_root)?;
    let default_tip = match &default {
        Some((_, full)) => Some(tip(repo_root, full)?),
        None => None,
    };
    let names_default = |name: &str| {
        default
            .as_ref()
            .is_some_and(|(short, _)| name == short || Some(name) == short.strip_prefix("origin/"))
    };
    if let Some(target) = target {
        let tip = repo
            .revparse_single(target)
            .and_then(|object| object.peel_to_commit())
            .map_err(|e| format!("cannot read {target}: {e}"))?
            .id();
        let on_default = default_tip == Some(tip) || names_default(target);
        return list_at(&repo, target, tip, on_default).map(Some);
    }
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let tip = head.peel_to_commit().map_err(|e| e.to_string())?.id();
    let name = if head.is_branch() {
        crate::git::name::reference_shorthand(&head)
            .display()
            .to_string()
    } else {
        "HEAD".to_string()
    };
    let on_default = default_tip == Some(tip) || (head.is_branch() && names_default(&name));
    list_at(&repo, &name, tip, on_default).map(Some)
}

/// [`list`] at a known tip; `on_default` says whether that tip is the
/// default branch.
///
/// # Errors
/// Returns an error when the records at `tip` cannot be read.
pub fn list_at(
    repo: &Repository,
    name: &str,
    tip: Oid,
    on_default: bool,
) -> Result<Listing, String> {
    let _judgment = history::judgment();
    let tip_commit = repo.find_commit(tip).map_err(|e| e.to_string())?;
    let mut listing = Listing::new(name, tip, on_default && !is_line(name));
    let tree = tip_commit.tree().map_err(|e| e.to_string())?;
    let records = records_from_tree(repo, &tree).map_err(|e| e.to_string())?;
    if !records.values().any(|r| r.kind == RecordKind::Task) {
        return Ok(listing);
    }
    if let Some(why) = shallow(repo) {
        listing.known = false;
        listing.not_known = Some(why);
        return Ok(listing);
    }
    let mut walk = history::revwalk(repo).map_err(|e| e.to_string())?;
    walk.push(tip).map_err(|e| e.to_string())?;
    let evidence = match read_history(repo, walk, &records) {
        Ok(evidence) => evidence,
        Err(error) => {
            listing.known = false;
            listing.not_known = Some(error);
            return Ok(listing);
        }
    };
    let paths = record_paths(repo, &tree)?;
    fill_tasks(repo, &paths, &records, &evidence, &mut listing)?;
    fill_epics(repo, &paths, &records, &mut listing)?;
    add_line_only(repo, name, tip, &records, &evidence, &mut listing)?;
    listing.sort();
    Ok(listing)
}

/// Why the history cannot be read to the end, when it cannot.
fn shallow(repo: &Repository) -> Option<String> {
    match history::is_shallow(repo) {
        Ok(false) => None,
        Ok(true) => Some("this clone is shallow, so its history cannot be read to the end".into()),
        Err(error) => Some(error.to_string()),
    }
}

/// Whether a branch name, short or full, local or fetched, is an
/// `integration/*` line.
fn is_line(name: &str) -> bool {
    let short = name
        .strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/remotes/origin/"))
        .or_else(|| name.strip_prefix("origin/"))
        .unwrap_or(name);
    short.starts_with("integration/")
}

/// The line a person reads for a task the program does not close.
const CLOSE_IT: &str = "close it or write what is open";

/// File the open tasks, and the complete ones whose work goes on.
fn fill_tasks(
    repo: &Repository,
    paths: &[(String, Oid, RecordKind)],
    records: &BTreeMap<String, Record>,
    evidence: &Evidence,
    listing: &mut Listing,
) -> Result<(), String> {
    let tip = Oid::from_str(&listing.tip).map_err(|e| e.to_string())?;
    for record in records.values() {
        if record.kind != RecordKind::Task {
            continue;
        }
        if record.status == "complete" {
            let Some((path, text)) = record_file(repo, paths, &record.id)? else {
                continue;
            };
            if let OpenLine::Valid { criteria, reason } = open_line(&text) {
                let mut entry = entry(record, Vec::new());
                entry.path = path;
                entry.open = criteria;
                entry.problem = Some(reason);
                listing.to_reopen.push(entry);
            }
            continue;
        }
        if task_closed(record) {
            continue;
        }
        let proofs: Vec<Proof> = evidence
            .proofs
            .get(&record.id)
            .map(|proofs| proofs.iter().map(|(_, p)| p.clone()).collect())
            .unwrap_or_default();
        let named = !proofs.is_empty();
        let mut entry = entry(record, proofs);
        let Some((path, text)) = record_file(repo, paths, &record.id)? else {
            if named {
                entry.problem = Some("its record cannot be read by its id".into());
                listing.undecided.push(entry);
            }
            continue;
        };
        entry.path = path;
        match open_line(&text) {
            OpenLine::Valid { criteria, .. } => {
                if named {
                    entry.open = criteria;
                    listing.partly_done.push(entry);
                }
            }
            OpenLine::Invalid(problem) => {
                if named {
                    entry.problem = Some(problem);
                    listing.undecided.push(entry);
                }
            }
            OpenLine::Absent => {
                let finished = match filled_block(&text) {
                    Ok(Some(reviewed)) if listing.on_default => still_landed(
                        repo,
                        &Claim {
                            id: &record.id,
                            text: &text,
                            reviewed: &reviewed,
                        },
                        tip,
                        &listing.target,
                    ),
                    Ok(Some(_)) => Err(format!(
                        "its record is finished; it closes once its work is on the default branch; \
                         {CLOSE_IT}"
                    )),
                    Ok(None) => Err(format!(
                        "work that names it is on {}; {CLOSE_IT}",
                        listing.target
                    )),
                    Err(why) => Err(format!("{why}; {CLOSE_IT}")),
                };
                match finished {
                    Ok(landed) => {
                        entry.landed = Some(landed);
                        listing.to_close.push(entry);
                    }
                    Err(why) => {
                        // A finished record names its own commit, so it is
                        // listed even when no commit names the task.
                        if named || filled_block(&text).is_ok_and(|b| b.is_some()) {
                            entry.problem = Some(why);
                            listing.named.push(entry);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The reviewed commit of a record's one active acceptance block when that
/// block is filled and complete against the record's criteria; `None`
/// without an active block; why not when the block cannot be used.
fn filled_block(text: &str) -> Result<Option<String>, String> {
    let blocks: Vec<super::record_text::FencedAcceptance> =
        super::record_text::acceptance_blocks(text)
            .into_iter()
            .filter(|block| !block.is_superseded())
            .collect();
    match blocks.as_slice() {
        [] => Ok(None),
        [block] => match &block.parsed {
            Ok(parsed) => {
                let criteria = super::record_text::parse_criteria(text).items;
                match super::record_text::check_acceptance(parsed, &criteria).first() {
                    None => Ok(Some(parsed.reviewed.clone())),
                    Some(problem) => {
                        Err(format!("its acceptance block is not complete: {problem}"))
                    }
                }
            }
            Err(error) => Err(format!(
                "its acceptance block cannot be read: {}",
                error.message
            )),
        },
        _ => Err("its record has more than one active acceptance block".into()),
    }
}

/// A finished record's claim: the task, its record text and the reviewed
/// commit its acceptance block names.
struct Claim<'a> {
    id: &'a str,
    text: &'a str,
    reviewed: &'a str,
}

/// Where a finished task's reviewed commit landed on `tip`, when its
/// reviewed work is still there: the commit exists, is an ancestor of
/// `tip`, is the task's own work ([`own_work`]), and every file outside the
/// records that the task changed holds on `tip` either the reviewed content
/// or a newer one. A file the task changed that is gone from `tip`, or that
/// holds the content from before the task (a change taken back under an
/// ordinary title), cannot be seen as landed; a file the reviewed change
/// itself deleted counts when it is still gone.
fn still_landed(
    repo: &Repository,
    claim: &Claim<'_>,
    tip: Oid,
    target: &str,
) -> Result<Landed, String> {
    let reviewed = claim.reviewed;
    let shown = reviewed.get(..12).unwrap_or(reviewed);
    let oid = Oid::from_str(reviewed)
        .map_err(|_| format!("its reviewed commit {shown} is not a commit id"))?;
    let reviewed_commit = match repo.find_commit(oid) {
        Ok(commit) => commit,
        Err(error) if error.code() == git2::ErrorCode::NotFound => {
            return Err(format!(
                "its reviewed commit {shown} is not in this repository"
            ));
        }
        Err(error) => return Err(error.to_string()),
    };
    if oid != tip && !history::descendant_of(repo, tip, oid).map_err(|e| e.to_string())? {
        return Err(format!("its reviewed commit {shown} is not on {target}"));
    }
    let (landing, outer_base) = landing_of(repo, oid, tip)?;
    let (inner_landing, base) = work_base(repo, landing, oid, outer_base, claim.id)?;
    let landing_commit = repo.find_commit(landing).map_err(|e| e.to_string())?;
    let inner_commit = match inner_landing {
        Some(inner) if inner != landing => {
            Some(repo.find_commit(inner).map_err(|e| e.to_string())?)
        }
        _ => None,
    };
    let base_tree = match base {
        Some(base) => Some(
            repo.find_commit(base)
                .and_then(|c| c.tree())
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };
    let reviewed_tree = reviewed_commit.tree().map_err(|e| e.to_string())?;
    let tip_tree = repo
        .find_commit(tip)
        .and_then(|c| c.tree())
        .map_err(|e| e.to_string())?;
    let mut changed = blob_changes(repo, base_tree.as_ref(), &reviewed_tree)?;
    own_work(
        repo,
        claim,
        &landing_commit,
        inner_commit.as_ref(),
        base,
        &reviewed_commit,
        &mut changed,
    )?;
    let later = blob_changes(repo, Some(&reviewed_tree), &tip_tree)?;
    for (path, (before, after)) in &changed {
        let now = later.get(path).map_or(*after, |(_, now)| *now);
        if now == *after {
            continue;
        }
        let path = crate::git::GitName::from_bytes(path);
        if now.is_zero() {
            return Err(format!(
                "its file {} is gone from {target}, so its change cannot be seen",
                path.display()
            ));
        }
        if now == *before {
            return Err(format!(
                "its change to {} is no longer on {target}",
                path.display()
            ));
        }
    }
    Ok(Landed {
        reviewed: reviewed.to_string(),
        commit: landing.to_string(),
        day: day_of(&landing_commit),
    })
}

/// Whether `reviewed` is the task's own work, narrowing `changed` to the
/// non-record paths changed by this task's own non-merge commits.
///
/// Rule: only non-merge commits belonging to the task count; a merge commit
/// never counts as the task's own work.
/// - For a non-merge `reviewed` commit: walks `reviewed`'s first-parent chain
///   back to `base` (skipping merges and stopping at any strict ancestor
///   naming another task), retains only paths those non-merge commits changed,
///   and requires attribution (a commit message naming `claim.id` on a
///   non-merge commit that changed a retained path, on the single-task
///   landing/inner landing, or a `## Deliverables` path match).
/// - For a merge `reviewed` commit: walks non-merge commits in `base..reviewed`
///   and keeps only paths changed by a non-merge commit that is not reachable
///   from another parent of `reviewed` and that either names `claim.id`,
///   changes a deliverable, or sits on the task-side first-parent chain of a
///   2-parent merge whose own message names `claim.id`.
fn own_work(
    repo: &Repository,
    claim: &Claim<'_>,
    landing: &git2::Commit<'_>,
    inner_landing: Option<&git2::Commit<'_>>,
    base: Option<Oid>,
    reviewed_commit: &git2::Commit<'_>,
    changed: &mut BTreeMap<Vec<u8>, (Oid, Oid)>,
) -> Result<(), String> {
    let shown = claim.reviewed.get(..12).unwrap_or(claim.reviewed);
    if changed.is_empty() {
        return Err(format!(
            "its reviewed commit {shown} changes only records, so it is not its work"
        ));
    }
    let reviewed = reviewed_commit.id();
    let names_it = |commit: &git2::Commit<'_>| {
        commit_names(&ascii_view(commit.message_bytes()))
            .iter()
            .any(|(id, _, _)| id == claim.id)
    };
    let deliverables = deliverable_paths(claim.text);
    let path_is_deliverable = |path: &[u8]| {
        deliverables.iter().any(|named| {
            let named = named.as_bytes();
            path == named
                || (path.starts_with(named)
                    && (named.ends_with(b"/") || path.get(named.len()) == Some(&b'/')))
        })
    };
    let reviewed_parents = history::parents(repo, reviewed_commit).map_err(|e| e.to_string())?;
    if reviewed_parents.len() > 1 {
        return own_work_merge(
            repo,
            claim.id,
            reviewed_commit,
            &reviewed_parents,
            base,
            shown,
            &names_it,
            &path_is_deliverable,
            changed,
        );
    }
    own_work_chain(
        repo,
        claim,
        landing,
        inner_landing,
        base,
        reviewed,
        shown,
        &names_it,
        &path_is_deliverable,
        changed,
    )
}

#[allow(clippy::too_many_arguments)]
fn own_work_merge(
    repo: &Repository,
    task_id: &str,
    reviewed_commit: &git2::Commit<'_>,
    reviewed_parents: &[Oid],
    base: Option<Oid>,
    shown: &str,
    names_it: &dyn Fn(&git2::Commit<'_>) -> bool,
    path_is_deliverable: &dyn Fn(&[u8]) -> bool,
    changed: &mut BTreeMap<Vec<u8>, (Oid, Oid)>,
) -> Result<(), String> {
    let reviewed = reviewed_commit.id();
    let mut task_paths = BTreeSet::new();
    let mut any_non_record_own = false;
    let mut walk = history::revwalk(repo).map_err(|e| e.to_string())?;
    walk.push(reviewed).map_err(|e| e.to_string())?;
    if let Some(base) = base {
        walk.hide(base).map_err(|e| e.to_string())?;
    }
    for oid in walk {
        let oid = oid.map_err(|e| e.to_string())?;
        let commit = repo.find_commit(oid).map_err(|e| e.to_string())?;
        let mut commit_paths =
            super::own_work::commit_non_record_paths(repo, &commit).map_err(|e| e.to_string())?;
        commit_paths.retain(|p| changed.contains_key(p));
        if commit_paths.is_empty() {
            continue;
        }
        // A commit reachable from more than one parent of the merge is not
        // uniquely one branch's work.
        let mut reaching = 0usize;
        for &parent in reviewed_parents {
            if parent == oid
                || history::descendant_of(repo, parent, oid).map_err(|e| e.to_string())?
            {
                reaching += 1;
            }
        }
        if reaching != 1 {
            continue;
        }
        if names_it(&commit) || commit_paths.iter().any(|p| path_is_deliverable(p)) {
            any_non_record_own = true;
            task_paths.extend(commit_paths);
        }
    }
    if reviewed_parents.len() == 2 && names_it(reviewed_commit) {
        let first = reviewed_parents[0];
        let second = reviewed_parents[1];
        let side_paths = super::own_work::branch_non_record_paths(repo, second, |cur, commit| {
            Ok(Some(cur) == base
                || cur == first
                || history::descendant_of(repo, first, cur)?
                || (history::parents(repo, commit)?.len() <= 1
                    && commit_names_another_task(commit.message_bytes(), task_id)))
        })
        .map_err(|e| e.to_string())?;
        for path in side_paths {
            if changed.contains_key(&path) {
                any_non_record_own = true;
                task_paths.insert(path);
            }
        }
    }
    changed.retain(|path, _| task_paths.contains(path));
    if !any_non_record_own || changed.is_empty() {
        return Err(format!(
            "its reviewed commit {shown} changes only records, so it is not its work"
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn own_work_chain(
    repo: &Repository,
    claim: &Claim<'_>,
    landing: &git2::Commit<'_>,
    inner_landing: Option<&git2::Commit<'_>>,
    base: Option<Oid>,
    reviewed: Oid,
    shown: &str,
    names_it: &dyn Fn(&git2::Commit<'_>) -> bool,
    path_is_deliverable: &dyn Fn(&[u8]) -> bool,
    changed: &mut BTreeMap<Vec<u8>, (Oid, Oid)>,
) -> Result<(), String> {
    // Non-merge reviewed commit: keep only non-record paths changed by
    // non-merge commits on `reviewed`'s own first-parent chain back to `base`.
    let mut named_by_own_work = false;
    let mut own_paths = BTreeSet::new();
    let mut current = reviewed;
    loop {
        if Some(current) == base {
            break;
        }
        let commit = repo.find_commit(current).map_err(|e| e.to_string())?;
        if current != reviewed && commit_names_another_task(commit.message_bytes(), claim.id) {
            break;
        }
        let parents = history::parents(repo, &commit).map_err(|e| e.to_string())?;
        if parents.len() <= 1 {
            let mut commit_paths = super::own_work::commit_non_record_paths(repo, &commit)
                .map_err(|e| e.to_string())?;
            commit_paths.retain(|p| changed.contains_key(p));
            if !commit_paths.is_empty() {
                if names_it(&commit) {
                    named_by_own_work = true;
                }
                own_paths.extend(commit_paths);
            }
        }
        let Some(&first) = parents.first() else {
            break;
        };
        current = first;
    }
    changed.retain(|path, _| own_paths.contains(path));
    if changed.is_empty() {
        return Err(format!(
            "its reviewed commit {shown} changes only records, so it is not its work"
        ));
    }
    if named_by_own_work || names_it(landing) || inner_landing.is_some_and(names_it) {
        return Ok(());
    }
    if changed.keys().any(|path| path_is_deliverable(path)) {
        return Ok(());
    }
    Err(format!(
        "its reviewed commit {shown} does not name it and changes none of its deliverables, \
         so it is not its work"
    ))
}

/// The paths a record's `## Deliverables` section names in backquotes,
/// without a leading `./`; a span with a space is never a path.
fn deliverable_paths(text: &str) -> Vec<String> {
    let Some(lines) = super::record_text::section_lines(text, "## Deliverables") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in &lines {
        for (at, span) in line.split('`').enumerate() {
            if at % 2 == 0 || span.is_empty() || span.contains([' ', '\t']) {
                continue;
            }
            let path = span.strip_prefix("./").unwrap_or(span);
            if !path.is_empty() && !path.starts_with(RECORDS_DIR) {
                out.push(path.to_string());
            }
        }
    }
    out
}

/// The commit on `tip`'s first-parent line that brought `reviewed`, and the
/// commit the task's work started from: the merge base of the landing's
/// first parent and `reviewed`, or `reviewed`'s own first parent when it
/// sits on the line itself.
fn landing_of(repo: &Repository, reviewed: Oid, tip: Oid) -> Result<(Oid, Option<Oid>), String> {
    let mut current = tip;
    loop {
        let commit = repo.find_commit(current).map_err(|e| e.to_string())?;
        let parents = history::parents(repo, &commit).map_err(|e| e.to_string())?;
        if current == reviewed {
            return Ok((current, parents.first().copied()));
        }
        let Some(first) = parents.first().copied() else {
            return Ok((current, None));
        };
        if first == reviewed
            || history::descendant_of(repo, first, reviewed).map_err(|e| e.to_string())?
        {
            current = first;
            continue;
        }
        let base = history::merge_base_opt(repo, first, reviewed).map_err(|e| e.to_string())?;
        return Ok((current, base));
    }
}

/// Narrow `outer_base` inside a joined merge (such as an integration line or
/// batch merge) so another task's earlier commits on the line never count as
/// `reviewed`'s own changes.
///
/// Follows the merged side of `landing` along its first-parent line; whenever
/// an inner merge brought `reviewed` in through a non-first parent (e.g. a
/// task branch merged onto an integration line), the base narrows to that
/// merge's first parent's merge-base with `reviewed`, and that merge is
/// returned as the task's inner landing. Finally, if a strict ancestor of
/// `reviewed` before `base` explicitly names another task (and not `task_id`),
/// the base stops there so a squashed predecessor on the same line does not
/// lend its product files to a records-only commit above it.
fn work_base(
    repo: &Repository,
    landing: Oid,
    reviewed: Oid,
    outer_base: Option<Oid>,
    task_id: &str,
) -> Result<(Option<Oid>, Option<Oid>), String> {
    if landing == reviewed {
        return Ok((None, outer_base));
    }
    let contains_reviewed = |commit: Oid| -> Result<bool, String> {
        Ok(commit == reviewed
            || history::descendant_of(repo, commit, reviewed).map_err(|e| e.to_string())?)
    };
    let side_holding_reviewed = |commit: Oid| -> Result<Option<Oid>, String> {
        let obj = repo.find_commit(commit).map_err(|e| e.to_string())?;
        let parents = history::parents(repo, &obj).map_err(|e| e.to_string())?;
        for &parent in parents.iter().skip(1) {
            if contains_reviewed(parent)? {
                return Ok(Some(parent));
            }
        }
        Ok(None)
    };

    let mut base = outer_base;
    let mut inner_landing = None;
    let mut current = side_holding_reviewed(landing)?;
    while let Some(oid) = current {
        if oid == reviewed || Some(oid) == base {
            break;
        }
        let commit = repo.find_commit(oid).map_err(|e| e.to_string())?;
        let parents = history::parents(repo, &commit).map_err(|e| e.to_string())?;
        let Some(&first) = parents.first() else {
            break;
        };
        if parents.len() > 1 && !contains_reviewed(first)? {
            inner_landing = Some(oid);
            base = history::merge_base_opt(repo, first, reviewed).map_err(|e| e.to_string())?;
            current = side_holding_reviewed(oid)?;
        } else {
            current = Some(first);
        }
    }

    // Stop before any squashed or stacked commit that explicitly names another
    // task (and not this one).
    let mut anc = repo
        .find_commit(reviewed)
        .and_then(|c| history::parents(repo, &c))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next();
    while let Some(oid) = anc {
        if Some(oid) == base {
            break;
        }
        let commit = repo.find_commit(oid).map_err(|e| e.to_string())?;
        if commit_names_another_task(commit.message_bytes(), task_id) {
            base = Some(oid);
            break;
        }
        anc = history::parents(repo, &commit)
            .map_err(|e| e.to_string())?
            .into_iter()
            .next();
    }

    Ok((inner_landing, base))
}

/// Per path outside the records, the blob before and after between two
/// trees (zero for a missing file).
fn blob_changes(
    repo: &Repository,
    from: Option<&git2::Tree<'_>>,
    to: &git2::Tree<'_>,
) -> Result<BTreeMap<Vec<u8>, (Oid, Oid)>, String> {
    let diff = repo
        .diff_tree_to_tree(from, Some(to), None)
        .map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for delta in diff.deltas() {
        let Some(path) = delta
            .new_file()
            .path_bytes()
            .or_else(|| delta.old_file().path_bytes())
        else {
            continue;
        };
        if path.starts_with(b"project-management/") {
            continue;
        }
        out.insert(
            path.to_vec(),
            (delta.old_file().id(), delta.new_file().id()),
        );
    }
    Ok(out)
}

/// File the open epics whose tasks are all closed once the listing's closes
/// are written. An epic reaches the default branch once, complete
/// (ADR-0102): on its line more tasks may still be filed, so no epic closes
/// anywhere but the default branch.
fn fill_epics(
    repo: &Repository,
    paths: &[(String, Oid, RecordKind)],
    records: &BTreeMap<String, Record>,
    listing: &mut Listing,
) -> Result<(), String> {
    if !listing.on_default {
        return Ok(());
    }
    let closing: BTreeSet<String> = listing.to_close.iter().map(|e| e.id.clone()).collect();
    let reopening: BTreeSet<String> = listing.to_reopen.iter().map(|e| e.id.clone()).collect();
    for record in records.values() {
        if record.kind != RecordKind::Epic || epic_closed(record) {
            continue;
        }
        let Some(tasks) = finished_tasks(records, record, &closing, &reopening) else {
            continue;
        };
        let mut entry = entry(record, Vec::new());
        entry.kind = "epic";
        entry.tasks = tasks;
        let Some((path, text)) = record_file(repo, paths, &record.id)? else {
            entry.problem = Some("its record cannot be read by its id".into());
            listing.undecided.push(entry);
            continue;
        };
        entry.path = path;
        match open_line(&text) {
            OpenLine::Valid { criteria, .. } => {
                entry.open = criteria;
                listing.partly_done.push(entry);
            }
            OpenLine::Invalid(problem) => {
                entry.problem = Some(problem);
                listing.undecided.push(entry);
            }
            OpenLine::Absent => listing.to_close.push(entry),
        }
    }
    Ok(())
}

/// An epic's task ids when it has tasks and every one is closed, counting
/// the tasks this listing closes and not those it opens again.
fn finished_tasks(
    records: &BTreeMap<String, Record>,
    epic: &Record,
    closing: &BTreeSet<String>,
    reopening: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let tasks: Vec<&Record> = records
        .values()
        .filter(|r| r.kind == RecordKind::Task && r.epic_id.as_deref() == Some(&epic.id))
        .collect();
    let closed = |task: &Record| {
        (task_closed(task) || closing.contains(&task.id)) && !reopening.contains(&task.id)
    };
    (!tasks.is_empty() && tasks.iter().all(|t| closed(t)))
        .then(|| tasks.iter().map(|t| t.id.clone()).collect())
}

/// Add the open tasks whose work is merged into an `integration/*` line and
/// not on the branch read.
fn add_line_only(
    repo: &Repository,
    name: &str,
    tip: Oid,
    records: &BTreeMap<String, Record>,
    evidence: &Evidence,
    listing: &mut Listing,
) -> Result<(), String> {
    let lines: Vec<(String, Oid)> = integration_lines(repo)?
        .into_iter()
        .filter(|(line, line_tip)| *line_tip != tip && !name.ends_with(line.as_str()))
        .collect();
    if lines.is_empty() {
        return Ok(());
    }
    // Each line's own commits once: a line walked earlier is hidden from the
    // next, so a commit two lines share is read for the first by name.
    let mut walked: Vec<Oid> = Vec::new();
    for (line, line_tip) in &lines {
        let mut walk = history::revwalk(repo).map_err(|e| e.to_string())?;
        walk.push(*line_tip).map_err(|e| e.to_string())?;
        walk.hide(tip).map_err(|e| e.to_string())?;
        for earlier in &walked {
            walk.hide(*earlier).map_err(|e| e.to_string())?;
        }
        walked.push(*line_tip);
        let on_line = read_history(repo, walk, records)?;
        for (id, proofs) in on_line.proofs {
            let Some(record) = records.get(&id) else {
                continue;
            };
            if record.kind != RecordKind::Task
                || task_closed(record)
                || evidence.proofs.contains_key(&id)
                || listing.line_only.iter().any(|e| e.id == id)
            {
                continue;
            }
            let mut entry = entry(record, proofs.into_iter().map(|(_, p)| p).collect());
            entry.line = Some(line.clone());
            listing.line_only.push(entry);
        }
    }
    Ok(())
}

/// An entry for `record`; its path is filled once its file is read.
fn entry(record: &Record, proof: Vec<Proof>) -> Entry {
    Entry {
        id: record.id.clone(),
        kind: "task",
        status: record.status.clone(),
        title: record.title.clone(),
        path: String::new(),
        proof,
        tasks: Vec::new(),
        open: Vec::new(),
        landed: None,
        problem: None,
        line: None,
        uid: record.uid.clone(),
    }
}

/// The `integration/*` lines, local and as last fetched from `origin`, one
/// per name (the fetched one when both exist).
fn integration_lines(repo: &Repository) -> Result<Vec<(String, Oid)>, String> {
    let mut lines: BTreeMap<String, Oid> = BTreeMap::new();
    for (glob, strip) in [
        ("refs/heads/integration/*", "refs/heads/"),
        ("refs/remotes/origin/integration/*", "refs/remotes/origin/"),
    ] {
        let references = repo.references_glob(glob).map_err(|e| e.to_string())?;
        for reference in references {
            let reference = reference.map_err(|e| e.to_string())?;
            let full = crate::git::name::reference_name(&reference);
            // A line name that is not UTF-8 is never an `integration/*` line.
            let Ok(full) = full.rule_text() else { continue };
            let Some(short) = full.strip_prefix(strip) else {
                continue;
            };
            let commit = reference.peel_to_commit().map_err(|e| e.to_string())?;
            lines.insert(short.to_string(), commit.id());
        }
    }
    Ok(lines.into_iter().collect())
}

// ---------------------------------------------------------------------------
// Writing the states.

/// One state the program writes in a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum Change {
    /// A finished task whose reviewed work landed closes.
    CloseTask {
        /// The task.
        id: String,
        /// Its record's path from the repository root.
        path: String,
        /// Where its reviewed work landed.
        landed: Landed,
        /// Its record's `uid` as the listing read it.
        #[serde(skip_serializing_if = "Option::is_none")]
        uid: Option<String>,
    },
    /// A complete task whose record says work goes on opens again.
    ReopenTask {
        /// The task.
        id: String,
        /// Its record's path from the repository root.
        path: String,
        /// The criteria its open lines keep open.
        criteria: Vec<String>,
        /// The open lines' reason.
        reason: String,
        /// Its record's `uid` as the listing read it.
        #[serde(skip_serializing_if = "Option::is_none")]
        uid: Option<String>,
    },
    /// An open epic whose tasks are all closed closes, when `epic status`
    /// accepts the close.
    CloseEpic {
        /// The epic.
        id: String,
        /// Its record's path from the repository root.
        path: String,
        /// Its record's `uid` as the listing read it.
        #[serde(skip_serializing_if = "Option::is_none")]
        uid: Option<String>,
        /// Its tasks with their records' paths, read back before the epic
        /// is written.
        tasks: Vec<(String, String)>,
    },
}

impl Change {
    /// The record the change writes.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::CloseTask { id, .. }
            | Self::ReopenTask { id, .. }
            | Self::CloseEpic { id, .. } => id,
        }
    }

    /// One line that says what the change does.
    #[must_use]
    pub fn describe(&self, target: &str) -> String {
        match self {
            Self::CloseTask { id, landed, .. } => format!(
                "{id}: complete, its reviewed work landed in {} on {target}, {}",
                short(&landed.commit),
                landed.day
            ),
            Self::ReopenTask { id, criteria, .. } => {
                format!("{id}: todo again, work goes on for {}", criteria.join(", "))
            }
            Self::CloseEpic { id, .. } => {
                format!("{id}: complete, every task of it is closed on {target}")
            }
        }
    }
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// The changes that bring the listing's records in line with their work.
/// Tasks come before epics, and an epic is written only after its tasks are
/// read back closed.
#[must_use]
pub fn changes(listing: &Listing) -> Vec<Change> {
    let mut out = Vec::new();
    let mut paths: BTreeMap<String, String> = BTreeMap::new();
    for entry in listing.to_close.iter().filter(|e| e.kind == "task") {
        let Some(landed) = entry.landed.clone() else {
            continue;
        };
        paths.insert(entry.id.clone(), entry.path.clone());
        out.push(Change::CloseTask {
            id: entry.id.clone(),
            path: entry.path.clone(),
            landed,
            uid: entry.uid.clone(),
        });
    }
    for entry in &listing.to_reopen {
        out.push(Change::ReopenTask {
            id: entry.id.clone(),
            path: entry.path.clone(),
            criteria: entry.open.clone(),
            reason: entry.problem.clone().unwrap_or_default(),
            uid: entry.uid.clone(),
        });
    }
    for entry in listing.to_close.iter().filter(|e| e.kind == "epic") {
        out.push(Change::CloseEpic {
            id: entry.id.clone(),
            path: entry.path.clone(),
            uid: entry.uid.clone(),
            tasks: entry
                .tasks
                .iter()
                .map(|task| (task.clone(), paths.get(task).cloned().unwrap_or_default()))
                .collect(),
        });
    }
    out
}

/// What writing one change did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Written {
    /// The record.
    pub id: String,
    /// The path written, from the repository root; `None` when nothing was.
    pub path: Option<String>,
    /// One line for a person: what was written, or why not.
    pub line: String,
}

/// How often a record that changes while it is written is read and decided
/// again before the program gives up on it.
const ATTEMPTS: usize = 3;

/// The file that serialises the program's record writes in one repository.
const LOCK_FILE: &str = "codeflow-records.lock";

/// Write each change into the working tree under `repo_root`. The program
/// holds one lock while it reads, decides and writes; each record is
/// decided again from the file it replaces, and compared with it directly
/// before the rename. Tasks are written first; an epic only once each of
/// its tasks reads back closed. A change that cannot be written gives one
/// line and the others go on; nothing here refuses.
#[must_use]
pub fn write(repo_root: &Path, target: &str, changes: &[Change]) -> Vec<Written> {
    let lock = crate::hooks::repo::open(repo_root).and_then(|repo| match repo {
        Some(repo) => crate::file_lock::lock_path_exclusive(&repo.commondir().join(LOCK_FILE)),
        None => Err("not a git repository".to_string()),
    });
    let _lock = match lock {
        Ok(lock) => lock,
        Err(why) => {
            return changes
                .iter()
                .map(|change| written(change, target, Err(format!("cannot take the lock: {why}"))))
                .collect();
        }
    };
    let mut out: Vec<Written> = changes
        .iter()
        .filter(|change| !matches!(change, Change::CloseEpic { .. }))
        .map(|change| written(change, target, write_task(repo_root, target, change)))
        .collect();
    for change in changes {
        if let Change::CloseEpic {
            id,
            path,
            uid,
            tasks,
        } = change
        {
            let result = tasks_read_back_closed(repo_root, tasks).and_then(|()| {
                close_epic(
                    repo_root,
                    &Target {
                        id,
                        path,
                        uid: uid.as_deref(),
                    },
                )
            });
            out.push(written(change, target, result));
        }
    }
    out
}

/// What one write did: the path written and, when the record was decided
/// again from a newer file, the line that says what was written instead of
/// the planned one.
type Done = (String, Option<String>);

fn written(change: &Change, target: &str, result: Result<Done, String>) -> Written {
    match result {
        Ok((path, line)) => Written {
            id: change.id().to_string(),
            path: Some(path),
            line: line.unwrap_or_else(|| change.describe(target)),
        },
        Err(why) => Written {
            id: change.id().to_string(),
            path: None,
            line: format!("{}: not written, {why}", change.id()),
        },
    }
}

/// The record one write is for: its id, its path and the `uid` the listing
/// read in it.
struct Target<'a> {
    id: &'a str,
    path: &'a str,
    uid: Option<&'a str>,
}

impl Target<'_> {
    /// Read the record now: its bytes' digest, its text and its parsed
    /// form, when the file is still the record the listing read, by its id
    /// and its `uid`.
    fn read(
        &self,
        tree: &crate::contained::Tree,
        kind: RecordKind,
    ) -> Result<(Vec<u8>, String, Record), String> {
        if self.path.is_empty() {
            return Err("its record has no path".into());
        }
        let bytes = tree.read(self.path, u64::MAX).map_err(|e| e.to_string())?;
        let digest = Sha256::digest(&bytes).to_vec();
        let text = String::from_utf8(bytes).map_err(|_| "its record is not UTF-8".to_string())?;
        let record = super::work_start::parse_record(&text, kind)?;
        if record.id != self.id {
            return Err(format!("{} holds {} now", self.path, record.id));
        }
        if record.uid.as_deref() != self.uid {
            return Err(format!(
                "{} carries another uid now than when the listing read it",
                self.path
            ));
        }
        Ok((digest, text, record))
    }
}

fn write_task(repo_root: &Path, target: &str, change: &Change) -> Result<Done, String> {
    match change {
        Change::CloseTask {
            id,
            path,
            landed,
            uid,
        } => close_task(
            repo_root,
            target,
            &Target {
                id,
                path,
                uid: uid.as_deref(),
            },
            landed,
        )
        .map(|path| (path, None)),
        Change::ReopenTask {
            id,
            path,
            criteria,
            reason,
            uid,
        } => reopen_task(
            repo_root,
            &Target {
                id,
                path,
                uid: uid.as_deref(),
            },
            criteria,
            reason,
        ),
        Change::CloseEpic { .. } => Err("an epic is written after its tasks".into()),
    }
}

/// Close one task: read it, check it is still the record the listing read,
/// decide again from what was read, and write only if the file is unchanged
/// directly before the rename; a change in between is read and decided
/// again. The instant between that last comparison and the rename stays
/// open: an edit made in it is replaced.
fn close_task(
    repo_root: &Path,
    target: &str,
    record: &Target<'_>,
    landed: &Landed,
) -> Result<String, String> {
    let tree = crate::contained::Tree::open(repo_root).map_err(|e| e.to_string())?;
    for _ in 0..ATTEMPTS {
        let (digest, before, _) = record.read(&tree, RecordKind::Task)?;
        still_closable(&before, &landed.reviewed)?;
        let after = closed_text(&before, target, landed)?;
        match super::status_verb::replace_if_unchanged(repo_root, record.path, &digest, &after) {
            Ok(()) => return Ok(record.path.to_string()),
            Err(super::status_verb::VerbError::Concurrent(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("its record kept changing while it was written".into())
}

/// Whether the record as read now still says the task is finished, by the
/// same block the listing found.
fn still_closable(text: &str, reviewed: &str) -> Result<(), String> {
    let record = super::work_start::parse_record(text, RecordKind::Task)?;
    if task_closed(&record) {
        return Err(format!("it is {} now", record.status));
    }
    if open_line(text) != OpenLine::Absent {
        return Err("its record says now what stays open".into());
    }
    match filled_block(text)? {
        Some(now) if now == reviewed => Ok(()),
        Some(_) => Err("its acceptance block names another reviewed commit now".into()),
        None => Err("its record has no filled acceptance block now".into()),
    }
}

/// Reopen one task through `task status`, which writes the reopen reason
/// and keeps its old acceptance block superseded. The whole decision, the
/// criteria and the reason, is taken from the file read under the lock;
/// when it differs from the listing's, the task is reopened by the file's
/// and the line says so. `task status` writes only when the record it reads
/// is the file read here, and the file is compared again directly before
/// the rename; a change in between is read and decided again. The instant
/// between that last comparison and the rename stays open.
fn reopen_task(
    repo_root: &Path,
    record: &Target<'_>,
    criteria: &[String],
    reason: &str,
) -> Result<Done, String> {
    let tree = crate::contained::Tree::open(repo_root).map_err(|e| e.to_string())?;
    for _ in 0..ATTEMPTS {
        let (digest, text, parsed) = record.read(&tree, RecordKind::Task)?;
        if parsed.status != "complete" {
            return Err(format!("it is {} now", parsed.status));
        }
        let OpenLine::Valid {
            criteria: now_criteria,
            reason: now_reason,
        } = open_line(&text)
        else {
            return Err("its record no longer says that work goes on".into());
        };
        let reopen = super::status_verb::StatusChange {
            target: "todo".into(),
            reason: Some(format!(
                "work goes on for {}: {now_reason}",
                now_criteria.join(", ")
            )),
            ..super::status_verb::StatusChange::default()
        };
        let expected = super::status_verb::Expected {
            path: record.path,
            digest: &digest,
        };
        match super::status_verb::set_status_expecting(
            repo_root,
            RecordKind::Task,
            record.id,
            &reopen,
            &expected,
        ) {
            Ok(_) => {
                let line = (now_criteria != criteria || now_reason != reason).then(|| {
                    format!(
                        "{}: todo again, decided from its record as it reads now: work goes on \
                         for {}",
                        record.id,
                        now_criteria.join(", ")
                    )
                });
                return Ok((record.path.to_string(), line));
            }
            Err(super::status_verb::VerbError::Concurrent(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("its record kept changing while it was written".into())
}

/// Each task of an epic, read back from the working tree, is closed.
fn tasks_read_back_closed(repo_root: &Path, tasks: &[(String, String)]) -> Result<(), String> {
    let tree = crate::contained::Tree::open(repo_root).map_err(|e| e.to_string())?;
    for (id, path) in tasks.iter().filter(|(_, path)| !path.is_empty()) {
        let bytes = tree.read(path, u64::MAX).map_err(|e| e.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{id}'s record is not UTF-8"))?;
        let record = super::work_start::parse_record(&text, RecordKind::Task)?;
        if !task_closed(&record) {
            return Err(format!("its task {id} is still {}", record.status));
        }
    }
    Ok(())
}

/// Close an epic through `epic status`, which judges the close as a hand
/// edit is judged and refuses what it would refuse. It writes only when
/// the record it reads is the file read here, still the epic the listing
/// read by its id and `uid`.
fn close_epic(repo_root: &Path, record: &Target<'_>) -> Result<Done, String> {
    let tree = crate::contained::Tree::open(repo_root).map_err(|e| e.to_string())?;
    let close = super::status_verb::StatusChange {
        target: "complete".into(),
        ..super::status_verb::StatusChange::default()
    };
    for _ in 0..ATTEMPTS {
        let (digest, _, _) = record.read(&tree, RecordKind::Epic)?;
        let expected = super::status_verb::Expected {
            path: record.path,
            digest: &digest,
        };
        match super::status_verb::set_status_expecting(
            repo_root,
            RecordKind::Epic,
            record.id,
            &close,
            &expected,
        ) {
            Ok(_) => return Ok((record.path.to_string(), None)),
            Err(super::status_verb::VerbError::Concurrent(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("its record kept changing while it was written".into())
}

/// `text` with status `complete` and, at the end of its Closeout, the
/// landed item: `- landed: <commit> on <target>, <day>`.
fn closed_text(text: &str, target: &str, landed: &Landed) -> Result<String, String> {
    let text = super::status_verb::set_frontmatter_value(text, "status", "complete")?;
    let item = format!("{LANDED_ITEM}{} on {target}, {}", landed.commit, landed.day);
    Ok(append_to_closeout(&text, &item))
}

/// Add `item` at the end of the `## Closeout` section, which is made when
/// the record has none.
fn append_to_closeout(text: &str, item: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let scanned = super::record_text::scan_record(&lines);
    let Some((_, end)) = super::record_text::section_span(&scanned, "## Closeout") else {
        let cut = text
            .char_indices()
            .rev()
            .find(|(_, c)| !matches!(c, '\n' | ' ' | '\t' | '\r'))
            .map_or(0, |(at, c)| at + c.len_utf8());
        return format!("{}\n\n## Closeout\n\n{item}\n", &text[..cut]);
    };
    let mut last = end;
    while last > 0 && lines[last - 1].trim_matches([' ', '\t', '\r']).is_empty() {
        last -= 1;
    }
    let mut out: Vec<String> = lines[..last].iter().map(|l| (*l).to_string()).collect();
    if lines[..last]
        .last()
        .is_some_and(|l| l.trim_start_matches(' ').starts_with("## "))
    {
        out.push(String::new());
    }
    out.push(item.to_string());
    out.push(String::new());
    if end < lines.len() {
        out.extend(lines[end..].iter().map(|l| (*l).to_string()));
    }
    out.join("\n")
}

// ---------------------------------------------------------------------------
// The landing.

/// A merge in progress: the commits it merges and the names they were
/// given (branch names, which name tasks the way a merge subject does).
#[derive(Debug, Clone, Default)]
pub struct Merge {
    /// The merged commits.
    pub heads: Vec<Oid>,
    /// The names the merge was given, as written.
    pub names: Vec<String>,
}

/// The merge in progress, for the landing hooks. A merge `git commit`
/// concludes has `MERGE_HEAD` and `MERGE_MSG`; an automatic merge reaches
/// `pre-merge-commit` before git writes them, so its heads come from
/// `reflog_action`, the `GIT_REFLOG_ACTION` git sets to `merge <names>`.
/// `None` when no merge is in progress.
///
/// # Errors
/// Returns an error when the repository cannot be read.
pub fn merge_in_progress(
    repo_root: &Path,
    reflog_action: Option<&str>,
) -> Result<Option<Merge>, String> {
    let Some(mut repo) = crate::hooks::repo::open(repo_root)? else {
        return Ok(None);
    };
    let mut merge = Merge::default();
    match repo.mergehead_foreach(|oid| {
        merge.heads.push(*oid);
        true
    }) {
        Ok(()) => {}
        Err(error) if error.code() == git2::ErrorCode::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    if !merge.heads.is_empty() {
        let message = match std::fs::read(repo.path().join("MERGE_MSG")) {
            Ok(bytes) => ascii_view(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        merge.names.extend(merged_branch(subject_of(&message)));
        return Ok(Some(merge));
    }
    let Some(rest) = reflog_action.and_then(|action| action.strip_prefix("merge ")) else {
        return Ok(None);
    };
    for name in rest
        .split(' ')
        .filter(|w| !w.is_empty() && !w.starts_with('-'))
    {
        let commit = match repo
            .revparse_single(name)
            .and_then(|object| object.peel_to_commit())
        {
            Ok(commit) => commit,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        merge.heads.push(commit.id());
        merge.names.push(name.to_string());
    }
    Ok((!merge.heads.is_empty()).then_some(merge))
}

/// The lines the landing hooks print for `merge`: when the checkout is the
/// default branch or an `integration/*` line, one line per open task the
/// merge names whose record keeps nothing open. The hooks write nothing
/// and stage nothing: `codeflow work settle --write` closes a finished
/// task once its work is on the default branch. `None` when the merge is
/// no landing.
///
/// # Errors
/// Returns an error when the repository cannot be read; the caller prints
/// it as one line and lets the merge go on.
pub fn landing_notes(repo_root: &Path, merge: &Merge) -> Result<Option<Vec<String>>, String> {
    let Some(repo) = crate::hooks::repo::open(repo_root)? else {
        return Ok(None);
    };
    let (target, receiving) = {
        let head = match repo.head() {
            Ok(head) => head,
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if !head.is_branch() {
            return Ok(None);
        }
        let target = crate::git::name::reference_shorthand(&head)
            .display()
            .to_string();
        (
            target,
            head.peel_to_commit().map_err(|e| e.to_string())?.id(),
        )
    };
    let default = default_branch(repo_root)?.map(|(short, _)| short);
    let default = default
        .as_deref()
        .map(|d| d.strip_prefix("origin/").unwrap_or(d));
    let into_default = default == Some(target.as_str());
    if !(is_line(&target) || into_default) || merge.heads.is_empty() {
        return Ok(None);
    }
    let _judgment = history::judgment();
    let mut index = repo.index().map_err(|e| e.to_string())?;
    if index.has_conflicts() {
        return Ok(None);
    }
    let tree_id = index.write_tree().map_err(|e| e.to_string())?;
    let tree = repo.find_tree(tree_id).map_err(|e| e.to_string())?;
    let records = records_from_tree(&repo, &tree).map_err(|e| e.to_string())?;
    // On a line, main's own commits a main sync brought are main's work.
    let main_tip = match default.filter(|_| !into_default) {
        Some(name) => branch_tip(&repo, name)?,
        None => None,
    };
    let evidence = merged_evidence(&repo, receiving, main_tip, &tree, merge, &records)?;
    let paths = record_paths(&repo, &tree)?;
    let mut lines = Vec::new();
    for id in evidence.proofs.keys() {
        let Some(record) = records.get(id) else {
            continue;
        };
        if record.kind != RecordKind::Task || task_closed(record) {
            continue;
        }
        let Some((_, text)) = record_file(&repo, &paths, id)? else {
            continue;
        };
        if open_line(&text) != OpenLine::Absent {
            continue;
        }
        lines.push(format!(
            "{id}: work that names it lands on {target}; {CLOSE_IT} (`{SETTLE_COMMAND}` closes it once its record is finished and its work is on the default branch)"
        ));
    }
    Ok(Some(lines))
}

/// The names `merge` carries: its commits' names not on the receiving
/// branch, and the ids its own names give, which count when the merge
/// changes a file outside the records.
fn merged_evidence(
    repo: &Repository,
    receiving: Oid,
    main_tip: Option<Oid>,
    tree: &git2::Tree<'_>,
    merge: &Merge,
    records: &BTreeMap<String, Record>,
) -> Result<Evidence, String> {
    let mut walk = history::revwalk(repo).map_err(|e| e.to_string())?;
    for oid in &merge.heads {
        walk.push(*oid).map_err(|e| e.to_string())?;
    }
    walk.hide(receiving).map_err(|e| e.to_string())?;
    if let Some(main_tip) = main_tip {
        walk.hide(main_tip).map_err(|e| e.to_string())?;
    }
    let mut evidence = read_history(repo, walk, records)?;
    let receiving_tree = repo
        .find_commit(receiving)
        .and_then(|c| c.tree())
        .map_err(|e| e.to_string())?;
    if !trees_differ_outside_records(tree, Some(&receiving_tree)) {
        return Ok(evidence);
    }
    let subject = format!("merge {}", merge.names.join(" "));
    let pairs: Vec<(&String, Oid)> = if merge.heads.len() == merge.names.len() {
        merge
            .names
            .iter()
            .zip(merge.heads.iter().copied())
            .collect()
    } else {
        merge
            .names
            .iter()
            .map(|name| (name, merge.heads[0]))
            .collect()
    };
    for (name, head) in pairs {
        let mut stop_tips = vec![receiving];
        if let Some(tip) = main_tip {
            stop_tips.push(tip);
        }
        for &other in &merge.heads {
            if other != head {
                stop_tips.push(other);
            }
        }
        let head_commit = repo.find_commit(head).map_err(|e| e.to_string())?;
        let day = day_of(&head_commit);
        for id in ids_in(name) {
            let id = resolve(&id, records);
            if !super::own_work::task_head_changes_outside_records(repo, &id, head, &stop_tips)
                .map_err(|e| e.to_string())?
            {
                continue;
            }
            let proofs = evidence.proofs.entry(id).or_default();
            if proofs
                .iter()
                .any(|(_, p)| p.named_by == NamedBy::MergedBranch)
            {
                continue;
            }
            proofs.insert(
                0,
                (
                    head,
                    Proof {
                        commit: head.to_string(),
                        day: day.clone(),
                        subject: subject.clone(),
                        pull_request: None,
                        branch: Some(name.clone()),
                        named_by: NamedBy::MergedBranch,
                    },
                ),
            );
        }
    }
    Ok(evidence)
}

/// The tip of branch `name`, as last fetched from `origin` when that exists,
/// else the local branch; `None` when neither does.
fn branch_tip(repo: &Repository, name: &str) -> Result<Option<Oid>, String> {
    for reference in [
        format!("refs/remotes/origin/{name}"),
        format!("refs/heads/{name}"),
    ] {
        match repo
            .find_reference(&reference)
            .and_then(|r| r.peel_to_commit())
        {
            Ok(commit) => return Ok(Some(commit.id())),
            Err(error) if error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(None)
}
