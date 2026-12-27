//! Work record lifecycle: the one judge of task, epic and spec status
//! (SPC-013 R-26 to R-35, R-51, R-83).
//!
//! Every edit is judged by the same functions, whoever made it: a status verb
//! judges its proposed content against the file it replaces, `codeflow ci`
//! and `validate --since` judge each changed record between two trees, and
//! `validate --docs` judges the whole tree against the migration baseline.
//! A verb is a safe editor, not the only writer.
//!
//! Rules apply from the recorded migration baseline (`work_records_baseline`
//! in `.codeflow/project.toml`) and by transition. A record whose bytes equal
//! its copy at the baseline is exempt (the exception is bound to that blob,
//! never to the id); a text-only edit of an older record warns; a status
//! change, a criteria change, a changed acceptance block or a record created
//! after the baseline applies the rules in full. Relationship errors are never
//! grandfathered. Without a recorded baseline every record is judged in full.
//! The baseline counts only when it is an ancestor of the judged commit, and
//! a range whose base predates it judges older records from their baseline
//! blobs.

use crate::workgraph::history;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use git2::Repository;

use crate::git::GitName;
use crate::remedy::{self, Finding};

use super::record_text::{
    acceptance_blocks, acceptance_warnings, check_acceptance, check_block, deferred_follow_up,
    historical_acceptance, outcome_word, parse_blocker, parse_cancellation, parse_criteria,
    reopen_reasons, AcceptanceBlock, CriteriaList, Criterion, FencedAcceptance,
};
use super::work_start::{record_kind_for_tree_path, RecordKind};
use super::{is_legacy_task_format_id, is_valid_epic_format_id, is_valid_spec_format_id};

/// The project-config key naming the migration baseline commit.
pub const BASELINE_KEY: &str = "work_records_baseline";

/// A record as the lifecycle rules read it.
#[derive(Debug, Clone)]
pub struct RecordView {
    pub kind: RecordKind,
    pub id: String,
    /// Repository-relative path with `/` separators.
    pub path: String,
    pub content: String,
    pub status: String,
    pub epic_id: Option<String>,
    pub specs: Vec<String>,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub integration_target: Option<String>,
    /// An epic's `parent_line`: the epic line its tasks land on when that
    /// line is another epic's (TSK-1286).
    pub parent_line: Option<String>,
    /// A task's `role` frontmatter value (SPC-013 R-120:
    /// `release-integration`), when set.
    pub role: Option<String>,
    /// A follow-up task's `follow_up_of`: the task it follows up.
    pub follow_up_of: Option<String>,
    pub body: String,
    pub criteria: CriteriaList,
    /// A spec's `open_questions` frontmatter list (`None` when absent), or
    /// why it is unreadable.
    pub open_questions: Result<Option<Vec<String>>, String>,
}

impl RecordView {
    /// Parse only a record's validated `id` and `status` from YAML frontmatter,
    /// skipping body/criteria parsing while preserving the exact error cases of
    /// [`RecordView::parse`].
    pub(crate) fn parse_id_and_status(
        kind: RecordKind,
        content: &str,
    ) -> Result<(String, String), String> {
        let data = crate::validate::parse_frontmatter_map(content.as_bytes())
            .map_err(|error| error.to_string())?;
        let field = |name: &str| {
            let value = crate::validate::get_string_field(&data, name);
            (!value.is_empty()).then_some(value)
        };
        let valid = |id: &str| match kind {
            RecordKind::Task => super::is_valid_task_format_id(id),
            RecordKind::Epic => is_valid_epic_format_id(id),
            RecordKind::Spec => is_valid_spec_format_id(id),
        };
        let id = field("id")
            .filter(|id| valid(id))
            .or_else(|| field("format_id").filter(|id| valid(id)))
            .ok_or_else(|| "record has no supported id".to_string())?;
        Ok((id, field("status").unwrap_or_default()))
    }

    /// Parse only a record's validated `id` and optional `uid` from YAML
    /// frontmatter, skipping body/criteria parsing while preserving the exact
    /// error cases of [`RecordView::parse`].
    pub(crate) fn parse_id_and_uid(
        kind: RecordKind,
        content: &str,
    ) -> Result<(String, Option<String>), String> {
        let data = crate::validate::parse_frontmatter_map(content.as_bytes())
            .map_err(|error| error.to_string())?;
        let field = |name: &str| {
            let value = crate::validate::get_string_field(&data, name);
            (!value.is_empty()).then_some(value)
        };
        let valid = |id: &str| match kind {
            RecordKind::Task => super::is_valid_task_format_id(id),
            RecordKind::Epic => is_valid_epic_format_id(id),
            RecordKind::Spec => is_valid_spec_format_id(id),
        };
        let id = field("id")
            .filter(|id| valid(id))
            .or_else(|| field("format_id").filter(|id| valid(id)))
            .ok_or_else(|| "record has no supported id".to_string())?;
        Ok((id, field("uid")))
    }

    /// Parse one record's text.
    ///
    /// # Errors
    ///
    /// Returns a message when the frontmatter is missing or unreadable, or
    /// the record has no supported id.
    pub fn parse(kind: RecordKind, path: &str, content: &str) -> Result<Self, String> {
        let (data, body) = crate::validate::parse_frontmatter(content.as_bytes())
            .map_err(|error| error.to_string())?;
        let field = |name: &str| {
            let value = crate::validate::get_string_field(&data, name);
            (!value.is_empty()).then_some(value)
        };
        let valid = |id: &str| match kind {
            RecordKind::Task => super::is_valid_task_format_id(id),
            RecordKind::Epic => is_valid_epic_format_id(id),
            RecordKind::Spec => is_valid_spec_format_id(id),
        };
        let id = field("id")
            .filter(|id| valid(id))
            .or_else(|| field("format_id").filter(|id| valid(id)))
            .ok_or_else(|| "record has no supported id".to_string())?;
        let list = |name: &str| -> Vec<String> {
            data.get(name)
                .and_then(serde_yaml::Value::as_sequence)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_yaml::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let body = String::from_utf8_lossy(&body).into_owned();
        Ok(Self {
            kind,
            criteria: parse_criteria(&body),
            open_questions: crate::validate::open_questions(&data),
            status: field("status").unwrap_or_default(),
            epic_id: field("epic_id"),
            specs: list("specs"),
            supersedes: list("supersedes"),
            superseded_by: field("superseded_by"),
            integration_target: field("integration_target"),
            parent_line: field(super::line_adoption::PARENT_LINE_FIELD),
            role: field("role"),
            // Spaces and tabs only (issue 79): another whitespace character
            // is part of the id, so a lookalike never names a task.
            follow_up_of: field("follow_up_of").map(|id| id.trim_matches([' ', '\t']).to_string()),
            id,
            path: path.to_string(),
            content: content.to_string(),
            body,
        })
    }

    fn blocks(&self) -> Vec<FencedAcceptance> {
        acceptance_blocks(&self.body)
    }

    pub(crate) fn active_blocks(&self) -> Vec<FencedAcceptance> {
        self.blocks()
            .into_iter()
            .filter(|block| !block.is_superseded())
            .collect()
    }

    pub(super) fn superseded_blocks(&self) -> Vec<FencedAcceptance> {
        self.blocks()
            .into_iter()
            .filter(FencedAcceptance::is_superseded)
            .collect()
    }

    /// Legacy `TSK-NNN-NNN` records are exempt from the criteria and
    /// acceptance rules (R-100).
    fn is_legacy(&self) -> bool {
        self.kind == RecordKind::Task && is_legacy_task_format_id(&self.id)
    }
}

/// Every record of one tree, by id.
#[derive(Debug, Clone, Default)]
pub struct Graph {
    pub records: BTreeMap<String, RecordView>,
}

/// An undecodable epic directory can still hold a task whose identity is ASCII.
/// Other non-record names remain outside the record inventory.
fn record_path_text(name: &GitName) -> Result<Option<&str>, String> {
    if let Ok(path) = name.rule_text() {
        return Ok(Some(path));
    }
    let parts: Vec<_> = name.bytes().split(|byte| *byte == b'/').collect();
    if let [b"project-management", b"epics", _, b"tasks", file] = parts.as_slice() {
        // Every supported task filename is ASCII. A non-ASCII filename
        // cannot be a task identity, but the enclosing epic name can.
        if file.is_ascii() {
            let file = std::str::from_utf8(file).map_err(|error| error.to_string())?;
            if record_kind_for_tree_path(&format!("project-management/tasks/{file}")).is_some() {
                return Err(format!("cannot decode work record path {}", name.display()));
            }
        }
    }
    Ok(None)
}

impl Graph {
    /// Read the checked-out records under `project-management/`.
    ///
    /// # Errors
    ///
    /// Returns an error if an inventory or record cannot be read, decoded or parsed.
    pub fn from_worktree(repo_root: &Path) -> Result<Self, String> {
        let pm = repo_root.join("project-management");
        let mut graph = Self::default();
        for (kind, files) in [
            (RecordKind::Epic, super::layout::epic_record_files(&pm)),
            (RecordKind::Spec, super::layout::spec_record_files(&pm)),
            (RecordKind::Task, super::layout::task_record_files(&pm)),
        ] {
            for path in files.map_err(|error| error.to_string())? {
                let content = std::fs::read_to_string(&path)
                    .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
                let relative =
                    crate::portable_path::slashed(path.strip_prefix(repo_root).unwrap_or(&path));
                if !crate::git::key_is_text(&relative) {
                    return Err(format!(
                        "cannot decode work record path {}",
                        crate::git::display_key(&relative)
                    ));
                }
                graph.insert(kind, &relative, &content)?;
            }
        }
        Ok(graph)
    }

    /// Read the records of a commit's tree.
    ///
    /// # Errors
    ///
    /// Returns a message when the revision or its tree cannot be read.
    pub fn from_revision(repo: &Repository, revision: &str) -> Result<Self, String> {
        let mut cache = HashMap::new();
        Self::from_revision_cached(repo, revision, &mut cache)
    }

    /// Read the records of a commit's tree, skipping subtrees outside
    /// `project-management/` and reusing parsed `RecordView`s by `(kind, blob)`.
    pub(crate) fn from_revision_cached(
        repo: &Repository,
        revision: &str,
        cache: &mut HashMap<(RecordKind, git2::Oid), RecordView>,
    ) -> Result<Self, String> {
        let commit = repo
            .revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map_err(|error| format!("cannot resolve {revision}: {}", error.message()))?;
        let tree = commit
            .tree()
            .map_err(|error| format!("cannot read the tree of {revision}: {}", error.message()))?;
        let mut graph = Self::default();
        let mut failure = None;
        crate::git::walk_tree(repo, &tree, &mut |name, entry| {
            // Skip every directory outside `project-management/` while still
            // descending into non-UTF-8 epic directories under it so
            // `record_path_text` keeps its exact undecodable-path refusal.
            if entry.kind() == Some(git2::ObjectType::Tree) {
                let bytes = name.bytes();
                if bytes != b"project-management" && !bytes.starts_with(b"project-management/") {
                    return crate::git::Walk::SkipTree;
                }
                return crate::git::Walk::Continue;
            }
            let path = match record_path_text(name) {
                Ok(Some(path)) => path,
                Ok(None) => return crate::git::Walk::Continue,
                Err(error) => {
                    failure = Some(error);
                    return crate::git::Walk::Stop;
                }
            };
            let Some(kind) = record_kind_for_tree_path(path) else {
                return crate::git::Walk::Continue;
            };
            let blob_id = entry.id();
            if let Some(cached) = cache.get(&(kind, blob_id)) {
                let mut record = cached.clone();
                record.path = path.to_string();
                if graph.records.contains_key(&record.id) {
                    failure = Some(format!("{path}: duplicate work id {}", record.id));
                    return crate::git::Walk::Stop;
                }
                graph.records.insert(record.id.clone(), record);
                return crate::git::Walk::Continue;
            }
            match repo.find_blob(blob_id) {
                Ok(blob) => {
                    let loaded = std::str::from_utf8(blob.content())
                        .map_err(|error| error.to_string())
                        .and_then(|content| {
                            RecordView::parse(kind, path, content)
                                .map_err(|error| format!("{path}: {error}"))
                        });
                    match loaded {
                        Ok(record) => {
                            if graph.records.contains_key(&record.id) {
                                failure = Some(format!("{path}: duplicate work id {}", record.id));
                                return crate::git::Walk::Stop;
                            }
                            cache.insert((kind, blob_id), record.clone());
                            graph.records.insert(record.id.clone(), record);
                            crate::git::Walk::Continue
                        }
                        Err(error) => {
                            failure = Some(if error.starts_with(&format!("{path}: ")) {
                                error
                            } else {
                                format!("{path}: {error}")
                            });
                            crate::git::Walk::Stop
                        }
                    }
                }
                Err(error) => {
                    failure = Some(format!("{path}: {}", error.message()));
                    crate::git::Walk::Stop
                }
            }
        })
        .map_err(|error| error.message().to_string())?;
        match failure {
            Some(failure) => Err(failure),
            None => Ok(graph),
        }
    }

    /// Every discovered record must be readable and have an unambiguous identity.
    fn insert(&mut self, kind: RecordKind, path: &str, content: &str) -> Result<(), String> {
        let record =
            RecordView::parse(kind, path, content).map_err(|error| format!("{path}: {error}"))?;
        if self.records.contains_key(&record.id) {
            return Err(format!("{path}: duplicate work id {}", record.id));
        }
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    fn get(&self, id: &str, kind: RecordKind) -> Option<&RecordView> {
        self.records.get(id).filter(|record| record.kind == kind)
    }

    fn tasks(&self) -> impl Iterator<Item = &RecordView> {
        self.records
            .values()
            .filter(|record| record.kind == RecordKind::Task)
    }

    /// Consumers of a spec: each epic or task whose own `specs` list names it
    /// (R-51, R-65).
    fn consumers(&self, spec_id: &str) -> Vec<&RecordView> {
        self.records
            .values()
            .filter(|record| record.kind != RecordKind::Spec)
            .filter(|record| record.specs.iter().any(|spec| spec == spec_id))
            .collect()
    }

    /// A copy with one record replaced, for judging a proposed edit.
    #[must_use]
    pub fn with(&self, record: RecordView) -> Self {
        let mut graph = self.clone();
        graph.records.insert(record.id.clone(), record);
        graph
    }
}

/// The migration baseline as a judge can see it: one commit per line of work
/// (`work_records_baseline`, a list of full 40-character commit ids; a single
/// string is read as a one-item list). List order carries no meaning.
///
/// A record whose bytes equal its copy in any listed baseline is legacy.
/// Otherwise it is judged from its ancestry-latest copies: of the baselines
/// that hold it, any whose commit is an ancestor of another holder is
/// dropped, the edit is judged as a transition from each remaining copy, and
/// any refusal refuses it.
#[derive(Debug, Clone)]
pub enum Baseline {
    /// No baseline recorded: every record is judged in full.
    NotRecorded,
    /// Recorded, but these commits are not in this clone's history (a
    /// shallow checkout): findings on records the range did not add warn.
    Unavailable(Vec<String>),
    /// Recorded but unusable (not a full commit id, not a commit, or not an
    /// ancestor of the judged commit): every record is judged in full and
    /// each reason is an error.
    Refused(Vec<String>),
    Available {
        commits: Vec<String>,
        /// The records of each baseline, in list order.
        graphs: Vec<Graph>,
        /// `ancestor[i][j]`: baseline `i` is a proper ancestor of baseline `j`.
        ancestor: Vec<Vec<bool>>,
    },
}

impl Baseline {
    /// Load the baseline named in `.codeflow/project.toml` for the checked-out
    /// `HEAD` (the verbs and `validate --docs`).
    #[must_use]
    pub fn load(repo_root: &Path) -> Self {
        let entries = match recorded_baseline(repo_root) {
            Ok(entries) => entries,
            Err(error) => return Self::Refused(vec![error]),
        };
        let repo = match Repository::discover(repo_root) {
            Ok(repo) => repo,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                return if entries.is_empty() {
                    Self::NotRecorded
                } else {
                    Self::Unavailable(entries)
                };
            }
            Err(error) => {
                return Self::Refused(vec![format!(
                    "cannot discover migration baseline repository: {error}"
                )])
            }
        };
        if entries.is_empty() {
            return Self::NotRecorded;
        }
        let head = match resolve_commit(&repo, "HEAD") {
            Ok(head) => head,
            Err(error) => return Self::Refused(vec![error]),
        };
        let mut cache = HashMap::new();
        Self::from_entries(&repo, &entries, head, &mut cache)
    }

    /// Resolve baseline entries for judging the commit `head`. An entry is
    /// read only as a full object id, never as a ref, tag, abbreviation or
    /// revision expression, so a snapshot cannot move while its string stays.
    fn from_entries(
        repo: &Repository,
        entries: &[String],
        head: Option<git2::Oid>,
        cache: &mut HashMap<(RecordKind, git2::Oid), RecordView>,
    ) -> Self {
        if entries.is_empty() {
            return Self::NotRecorded;
        }
        let mut refused = Vec::new();
        let mut missing = Vec::new();
        let mut resolved: Vec<(String, git2::Oid)> = Vec::new();
        for entry in entries {
            let full = entry.len() == 40
                && entry
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            let Some(oid) = full.then(|| git2::Oid::from_str(entry).ok()).flatten() else {
                refused.push(format!(
                    "{BASELINE_KEY} entry `{entry}` is not a full 40-character lowercase commit id; tags, refs, abbreviations and revision expressions are refused"
                ));
                continue;
            };
            match repo.find_object(oid, None) {
                Err(error) if error.code() == git2::ErrorCode::NotFound => {
                    missing.push(entry.clone());
                }
                Err(error) => {
                    refused.push(format!("cannot read {BASELINE_KEY} entry {entry}: {error}"));
                }
                Ok(object) if object.kind() != Some(git2::ObjectType::Commit) => {
                    refused.push(format!("{BASELINE_KEY} entry {entry} is not a commit"));
                }
                Ok(_) => {
                    let contained = match head {
                        Some(head) => contains(repo, head, oid),
                        None => Ok(false),
                    };
                    match contained {
                        Err(error) => refused.push(format!("cannot read ancestry of {BASELINE_KEY} entry {entry}: {error}")),
                        Ok(false) => refused.push(format!(
                            "{BASELINE_KEY} entry {entry} is not an ancestor of the commit being judged; every baseline must be a commit this history contains"
                        )),
                        Ok(true) => {
                            if !resolved.iter().any(|(_, seen)| *seen == oid) {
                                resolved.push((entry.clone(), oid));
                            }
                        }
                    }
                }
            }
        }
        if !refused.is_empty() {
            return Self::Refused(refused);
        }
        if !missing.is_empty() {
            return Self::Unavailable(missing);
        }
        let mut graphs = Vec::new();
        for (entry, oid) in &resolved {
            match Graph::from_revision_cached(repo, &oid.to_string(), cache) {
                Ok(graph) => graphs.push(graph),
                Err(error) => {
                    return Self::Refused(vec![format!(
                        "cannot read {BASELINE_KEY} entry {entry}: {error}"
                    )])
                }
            }
        }
        let mut ancestor = Vec::new();
        for (_, older) in &resolved {
            let mut row = Vec::new();
            for (_, newer) in &resolved {
                match contains(repo, *newer, *older) {
                    Ok(contains) => row.push(older != newer && contains),
                    Err(error) => {
                        return Self::Refused(vec![format!(
                            "cannot read migration baseline ancestry: {error}"
                        )])
                    }
                }
            }
            ancestor.push(row);
        }
        Self::Available {
            commits: resolved.into_iter().map(|(entry, _)| entry).collect(),
            graphs,
            ancestor,
        }
    }

    /// The copies a record is judged from: those of the listed baselines
    /// holding it whose commit is not an ancestor of another holder.
    fn copies(&self, id: &str) -> Vec<&RecordView> {
        let Self::Available {
            graphs, ancestor, ..
        } = self
        else {
            return Vec::new();
        };
        let holders: Vec<usize> = (0..graphs.len())
            .filter(|&index| graphs[index].records.contains_key(id))
            .collect();
        holders
            .iter()
            .filter(|&&older| !holders.iter().any(|&newer| ancestor[older][newer]))
            .filter_map(|&index| graphs[index].records.get(id))
            .collect()
    }

    /// Whether the record's bytes equal its copy in any listed baseline,
    /// before or after `ids backfill` added its `uid` line. The backfill is
    /// part of the migration (R-3, R-25): it brings the record under the uid
    /// checks, which judge that line on their own (R-2), and leaves the
    /// exception bound to the rest of the blob (R-83).
    fn is_legacy_blob(&self, record: &RecordView) -> bool {
        match self {
            Self::Available { graphs, .. } => {
                let backfilled = without_backfilled_uid(&record.content);
                graphs.iter().any(|graph| {
                    graph.records.get(&record.id).is_some_and(|old| {
                        old.content == record.content
                            || backfilled.as_deref() == Some(old.content.as_str())
                    })
                })
            }
            _ => false,
        }
    }

    /// The refusals of an unusable baseline.
    #[must_use]
    pub fn errors(&self) -> Vec<String> {
        match self {
            Self::Refused(reasons) => reasons.clone(),
            _ => Vec::new(),
        }
    }

    /// Whether a baseline copy of the record is already complete: a task
    /// completed before the migration (R-83), whose Closeout may carry the
    /// historical form of R-101 instead of an acceptance block.
    fn completed_before(&self, record: &RecordView) -> bool {
        self.copies(&record.id)
            .iter()
            .any(|old| old.status == "complete")
    }

    /// Completed before the migration and reopened since. A reopen of a
    /// record without an acceptance block adds a `- reopened:` line (R-30),
    /// so more reopen lines than every complete baseline copy has means a
    /// reopen after the baseline: its re-completion applies the new rules
    /// in full (R-83).
    fn reopened_since(&self, record: &RecordView) -> bool {
        let reopens = reopen_reasons(&record.body).len();
        let copies: Vec<&RecordView> = self
            .copies(&record.id)
            .into_iter()
            .filter(|old| old.status == "complete")
            .collect();
        !copies.is_empty()
            && copies
                .iter()
                .all(|old| reopen_reasons(&old.body).len() < reopens)
    }

    /// Whether a record was created after every baseline.
    fn is_new(&self, record: &RecordView) -> bool {
        match self {
            Self::NotRecorded | Self::Refused(_) => true,
            Self::Unavailable(_) => false,
            Self::Available { .. } => self.copies(&record.id).is_empty(),
        }
    }

    /// The visible warning of a checkout that cannot see the baseline.
    fn warning(&self) -> Option<Finding> {
        match self {
            Self::Unavailable(commits) => Some(Finding::new(
                format!(
                    "work-records migration baseline {} is not in this clone's history; records the range did not add are judged leniently",
                    commits.join(", ")
                ),
                remedy::BASELINE_HISTORY.remedy(),
            )),
            _ => None,
        }
    }

    /// How fully the rules apply to a record that no transition touched.
    fn mode(&self, record: &RecordView) -> Mode {
        match self {
            Self::NotRecorded | Self::Refused(_) => Mode::Strict,
            Self::Unavailable(_) => Mode::Lenient,
            Self::Available { .. } if self.is_legacy_blob(record) => Mode::Exempt,
            Self::Available { .. } => {
                let copies = self.copies(&record.id);
                if !copies.is_empty() && copies.iter().all(|old| !significant_change(old, record)) {
                    Mode::Lenient
                } else {
                    Mode::Strict
                }
            }
        }
    }
}

/// `content` without the frontmatter `uid:` line `ids backfill` writes, or
/// `None` when its frontmatter has no such line.
pub(super) fn without_backfilled_uid(content: &str) -> Option<String> {
    let mut lines = content.split_inclusive('\n');
    let first = lines.next()?;
    if super::record_text::without_line_ending(first).trim_end_matches([' ', '\t']) != "---" {
        return None;
    }
    let mut out = String::from(first);
    let (mut removed, mut closed) = (false, false);
    for line in lines {
        if !closed {
            if super::record_text::without_line_ending(line).trim_end_matches([' ', '\t']) == "---"
            {
                closed = true;
            } else if !removed && line.starts_with("uid:") {
                removed = true;
                continue;
            }
        }
        out.push_str(line);
    }
    (removed && closed).then_some(out)
}

fn resolve_commit(repo: &Repository, revision: &str) -> Result<Option<git2::Oid>, String> {
    // revparse reports NotFound for an unborn HEAD. The HEAD reader distinguishes
    // that legitimate state from an unreadable reference or an unknown revision.
    let commit = if revision == "HEAD" {
        match repo.head() {
            Ok(head) => head.peel_to_commit(),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok(None),
            Err(error) => return Err(format!("cannot resolve HEAD to a commit: {error}")),
        }
    } else {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
    };
    commit
        .map(|commit| Some(commit.id()))
        .map_err(|error| format!("cannot resolve {revision} to a commit: {error}"))
}

/// Whether `commit` is `tip` or one of its ancestors.
fn contains(repo: &Repository, tip: git2::Oid, commit: git2::Oid) -> Result<bool, String> {
    if tip == commit {
        return Ok(true);
    }
    history::descendant_of(repo, tip, commit).map_err(|error| error.to_string())
}

/// The baseline entries of a parsed project config: a list, or a single
/// string read as a one-item list. Entries are exact strings; their form is
/// checked when they are resolved.
fn baseline_entries(config: Option<&toml::Value>) -> Result<Vec<String>, String> {
    let values: Vec<&str> = match config.and_then(|config| config.get(BASELINE_KEY)) {
        None => Vec::new(),
        Some(toml::Value::String(value)) => vec![value.as_str()],
        Some(toml::Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .ok_or_else(|| format!("{BASELINE_KEY} entries must be strings"))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => {
            return Err(format!(
                "{BASELINE_KEY} must be a string or an array of strings"
            ))
        }
    };
    let mut entries: Vec<String> = Vec::new();
    for value in values {
        if !entries.iter().any(|seen| seen == value) {
            entries.push(value.to_string());
        }
    }
    Ok(entries)
}

/// The recorded migration baseline entries of the checked-out tree; empty
/// when none.
///
/// # Errors
///
/// Refuses an unreadable, non-UTF-8 or malformed project file, or a baseline
/// field that is not a string or list of strings. Only a missing file is absent.
pub fn recorded_baseline(repo_root: &Path) -> Result<Vec<String>, String> {
    let path = repo_root.join(".codeflow/project.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && crate::absence::proven_absent(&path).map_err(|error| error.to_string())? =>
        {
            return Ok(Vec::new())
        }
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let config = text
        .parse::<toml::Value>()
        .map_err(|error| error.to_string())?;
    baseline_entries(Some(&config))
}

/// A commit's `.codeflow/project.toml`, parsed; `None` when the commit has
/// no such file. A file that is not valid UTF-8 or TOML is an error.
fn project_table_at(repo: &Repository, commit: git2::Oid) -> Result<Option<toml::Table>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|commit| commit.tree())
        .map_err(|error| error.to_string())?;
    let entry = match tree.get_path(Path::new(".codeflow/project.toml")) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let blob = repo
        .find_blob(entry.id())
        .map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(blob.content()).map_err(|error| error.to_string())?;
    text.parse::<toml::Table>()
        .map(Some)
        .map_err(|error| format!(".codeflow/project.toml at {commit}: {error}"))
}

/// The working tree's `.codeflow/project.toml`, parsed; `None` when it is
/// proven absent.
fn project_table_in(repo_root: &Path) -> Result<Option<toml::Table>, String> {
    let path = repo_root.join(".codeflow/project.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && crate::absence::proven_absent(&path).map_err(|error| error.to_string())? =>
        {
            return Ok(None)
        }
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    text.parse::<toml::Table>()
        .map(Some)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// The refusals for a change to the Outcome adoption marker (TSK-435): the
/// head's project state file (the working tree's when `head` is `None`)
/// judged against the file at `target`. The caller passes the tip of the
/// branch the change lands on, from an identity the change cannot choose
/// (the destination's advertisement, the hosting platform's target, or the
/// target branch's ref), never a merge-base or a `--base` boundary. Only
/// what the change itself does is judged: a head whose marker matches the
/// marker at every best fork point from `target` leaves the target's own
/// list in place when it merges, whatever that list now is. It does not
/// depend on durable work tracking. A head that does not resolve has no
/// file, which reads as a removed marker; an unreadable marker, at the head
/// or at the target, is always judged, and an unreadable target refuses.
///
/// # Errors
///
/// Returns a message when the repository, `target`, the fork point or a
/// project state file cannot be read; the caller refuses.
pub fn outcome_marker_errors(
    repo_root: &Path,
    target: &str,
    head: Option<&str>,
) -> Result<Vec<String>, String> {
    use super::outcome::Adoption;
    let repo = Repository::discover(repo_root).map_err(|error| error.message().to_string())?;
    let target_commit = resolve_commit(&repo, target)?
        .ok_or_else(|| format!("cannot resolve {target} to a commit"))?;
    let target_state = project_table_at(&repo, target_commit)?;
    let (head_state, head_commit) = match head {
        Some(head) => match resolve_commit(&repo, head)? {
            Some(commit) => (project_table_at(&repo, commit)?, Some(commit)),
            None => (None, None),
        },
        None => (project_table_in(repo_root)?, resolve_commit(&repo, "HEAD")?),
    };
    let adoption =
        |state: Option<&toml::Table>| state.map_or(Adoption::Unmarked, Adoption::in_table);
    let head_adoption = adoption(head_state.as_ref());
    // The shortcut needs a readable list on both sides and a head that
    // leaves the marker as every best fork point held it; anything else is
    // judged against the target, which refuses an unreadable target list.
    let readable = |state: &Adoption| !matches!(state, Adoption::Unreadable(_));
    if let (Some(head_commit), true, true) = (
        head_commit,
        readable(&adoption(target_state.as_ref())),
        readable(&head_adoption),
    ) {
        // The guarded reader refuses a shallow cut, an overlay or unreadable
        // history, so an unprovable fork point never skips the judgment.
        let forks = match history::merge_bases(&repo, target_commit, head_commit) {
            Ok(forks) => forks,
            // Histories proven unrelated: the head is judged whole.
            Err(error) if error.code() == git2::ErrorCode::NotFound => Vec::new(),
            Err(error) => {
                return Err(format!(
                    "no merge-base of {target} and the head: {}",
                    error.message()
                ))
            }
        };
        let mut unchanged = !forks.is_empty();
        for fork in forks {
            unchanged &= adoption(project_table_at(&repo, fork)?.as_ref()) == head_adoption;
        }
        if unchanged {
            return Ok(Vec::new());
        }
    }
    Ok(
        super::outcome::marker_change_errors(target_state.as_ref(), head_state.as_ref())
            .into_iter()
            .map(|error| format!(".codeflow/project.toml: {error}"))
            .collect(),
    )
}

/// The baseline entries recorded in a commit's `.codeflow/project.toml`.
fn baseline_at(repo: &Repository, commit: git2::Oid) -> Result<Vec<String>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|commit| commit.tree())
        .map_err(|error| error.to_string())?;
    let entry = match tree.get_path(Path::new(".codeflow/project.toml")) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let blob = repo
        .find_blob(entry.id())
        .map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(blob.content()).map_err(|error| error.to_string())?;
    let config = text
        .parse::<toml::Value>()
        .map_err(|error| error.to_string())?;
    baseline_entries(Some(&config))
}

/// The baseline that governs a range, and the notices about it. Trust comes
/// from the target (the pull request's base tip, or the `--since` revision),
/// never from the merge-base: when the target records a baseline, that list
/// exempts records and a change to it inside the range only takes effect
/// after it lands. A target list that cannot be evaluated against the
/// proposed history is refused, never replaced by the head's list. When the
/// target records none, the range introduces the migration (an adopter's
/// first update, or a release into a target that predates the rules); the
/// head's list governs, every entry must be an ancestor of the head, and
/// every entry is named for the human reviewer.
#[cfg(test)]
fn range_baseline(
    repo_root: &Path,
    repo: &Repository,
    target: git2::Oid,
    head: Option<&str>,
) -> (Baseline, Vec<Finding>) {
    let mut cache = HashMap::new();
    range_baseline_cached(repo_root, repo, target, head, &mut cache)
}

fn range_baseline_cached(
    repo_root: &Path,
    repo: &Repository,
    target: git2::Oid,
    head: Option<&str>,
    cache: &mut HashMap<(RecordKind, git2::Oid), RecordView>,
) -> (Baseline, Vec<Finding>) {
    let refuse = |error: String| {
        (
            Baseline::Refused(vec![format!("cannot read migration baseline: {error}")]),
            Vec::new(),
        )
    };
    let head_commit = match resolve_commit(repo, head.unwrap_or("HEAD")) {
        Ok(head) => head,
        Err(error) => return refuse(error),
    };
    let base_list = match baseline_at(repo, target) {
        Ok(entries) => entries,
        Err(error) => return refuse(error),
    };
    let head_list = match head {
        Some(_) => match head_commit
            .map(|commit| baseline_at(repo, commit))
            .transpose()
        {
            Ok(entries) => entries.unwrap_or_default(),
            Err(error) => return refuse(error),
        },
        None => match recorded_baseline(repo_root) {
            Ok(entries) => entries,
            Err(error) => return refuse(error),
        },
    };
    let mut notices = Vec::new();
    if base_list.is_empty() {
        if !head_list.is_empty() {
            notices.push(Finding::new(
                format!(
                    "this change introduces {BASELINE_KEY}; every record unchanged from these snapshots is legacy, so the human reviewer approves each: {}",
                    head_list.join(", ")
                ),
                remedy::BASELINE_REVIEW.remedy(),
            ));
        }
        return (
            Baseline::from_entries(repo, &head_list, head_commit, cache),
            notices,
        );
    }
    if head_list != base_list {
        let added: Vec<&str> = head_list
            .iter()
            .filter(|e| !base_list.contains(e))
            .map(String::as_str)
            .collect();
        let removed: Vec<&str> = base_list
            .iter()
            .filter(|e| !head_list.contains(e))
            .map(String::as_str)
            .collect();
        let describe = |entries: &[&str]| {
            if entries.is_empty() {
                "none".to_string()
            } else {
                entries.join(", ")
            }
        };
        notices.push(Finding::new(
            format!(
                "this change edits {BASELINE_KEY} (added {}; removed {}{}); the target's list judges this change, and the edit takes effect after it lands",
                describe(&added),
                describe(&removed),
                if added.is_empty() && removed.is_empty() { "; reordered" } else { "" }
            ),
            remedy::BASELINE_REVIEW.remedy(),
        ));
    }
    let baseline = match Baseline::from_entries(repo, &base_list, head_commit, cache) {
        Baseline::Refused(reasons) => Baseline::Refused(
            reasons
                .into_iter()
                .map(|reason| {
                    let hint = if reason.contains("not an ancestor") {
                        "; bring the branch up to date with its target"
                    } else {
                        ""
                    };
                    format!("the target's {reason}{hint}")
                })
                .collect(),
        ),
        governed => governed,
    };
    (baseline, notices)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Bound to the exact baseline blob: the new rules are not applied.
    Exempt,
    /// An edit that is not a transition: findings warn.
    Lenient,
    /// Findings block.
    Strict,
}

/// A lifecycle finding classified where the check produces it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LifecycleProblem {
    /// The record omits presentation or uses the wrong form.
    Shape(String),
    /// The record or history fails a lifecycle requirement.
    State(String),
}

impl LifecycleProblem {
    fn message(&self) -> &str {
        match self {
            Self::Shape(message) | Self::State(message) => message,
        }
    }
}

/// A lifecycle problem and the record it concerns, when it has one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LifecycleFinding {
    pub path: Option<String>,
    pub problem: LifecycleProblem,
}

impl std::fmt::Display for LifecycleFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(path) = &self.path {
            write!(f, "{path}: ")?;
        }
        f.write_str(self.problem.message())
    }
}

/// The findings of one judgement.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    problems: Vec<LifecycleFinding>,
    /// The blocking findings as text for callers that apply the existing gate.
    pub errors: Vec<String>,
    /// Warnings, each with the step that clears it (R-80).
    pub warnings: Vec<Finding>,
    /// Facts a reviewer should see that are neither errors nor warnings,
    /// such as a change to the baseline list.
    pub notices: Vec<Finding>,
}

impl Verdict {
    /// Findings subject to the caller's gate, with their original classification.
    #[must_use]
    pub fn problems(&self) -> &[LifecycleFinding] {
        &self.problems
    }

    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty()
    }

    fn apply_state(&mut self, mode: Mode, path: &str, problems: Vec<String>) {
        self.apply(
            mode,
            path,
            problems.into_iter().map(LifecycleProblem::State),
        );
    }

    fn add_state_errors(&mut self, problems: impl IntoIterator<Item = String>) {
        self.problems
            .extend(problems.into_iter().map(|message| LifecycleFinding {
                path: None,
                problem: LifecycleProblem::State(message),
            }));
    }

    fn apply(
        &mut self,
        mode: Mode,
        path: &str,
        problems: impl IntoIterator<Item = LifecycleProblem>,
    ) {
        let findings = problems.into_iter().map(|problem| LifecycleFinding {
            path: Some(path.to_string()),
            problem,
        });
        match mode {
            Mode::Exempt => {}
            Mode::Lenient => self.warnings.extend(findings.map(|finding| {
                Finding::new(
                    finding.to_string(),
                    remedy::RECORD_BASELINE_EXEMPT.with(&[("path", path)]),
                )
            })),
            Mode::Strict => self.problems.extend(findings),
        }
    }

    fn sort(&mut self) {
        self.problems.sort();
        self.problems.dedup();
        self.errors = self.problems.iter().map(ToString::to_string).collect();
        self.errors.sort_by(|a, b| crate::ids::compare_ids(a, b));
        self.errors.dedup();
        self.warnings.sort_by(Finding::by_text);
        self.warnings.dedup();
        self.notices.sort_by(Finding::by_text);
        self.notices.dedup();
    }
}

/// What a judge knows about the change beyond the two record states: the
/// tree it started from and the paths it touches. `None` means unknown, and
/// the rules that need it are left to the judge that knows it (CI and
/// `validate --since` know both).
#[derive(Debug, Clone, Copy, Default)]
pub struct ChangeContext<'a> {
    pub base: Option<&'a Graph>,
    pub changed_paths: Option<&'a [String]>,
    /// Records whose status left `complete` at some commit of the range,
    /// judged per commit so a reopen and re-completion inside one range is
    /// still seen (R-83).
    pub reopened: Option<&'a BTreeSet<String>>,
    /// On a release range, the records it brings from verified lines, each
    /// judged where it was introduced there (SPC-013 R-120).
    pub brought: Option<&'a Brought>,
    /// Specs implemented at some earlier commit of the base's history, so
    /// frozen though a later supersession or reopen left them open at the
    /// base (TSK-169).
    pub shipped: Option<&'a BTreeSet<String>>,
}

/// A release range's brought records, each judged where it was introduced
/// on its line instead of across the whole range (SPC-013 R-120, TSK-140
/// AC-11 to AC-13). Only a record every change of which the range brings
/// from a verified line is listed; a record the range also changes
/// directly is judged in full.
#[derive(Debug, Clone, Default)]
pub struct Brought {
    /// Records whose only change is the `uid` line `ids backfill` writes,
    /// landed on a line: the backfill was judged there, and the uid checks
    /// judge the line on their own.
    pub backfills: BTreeSet<String>,
    /// Specs brought `approved` or `superseded`: the problem of the landing
    /// that made the change on the line, `None` when it was planning-only.
    pub approvals: BTreeMap<String, Option<String>>,
    /// Complete tasks without an acceptance block whose record last changed
    /// on their line at or before its records cutoff: the notice that lists
    /// each as information.
    pub legacy: BTreeMap<String, String>,
}

/// The finding a legacy record's notice replaces (TSK-140 AC-13).
const NO_BLOCK: &str = "a complete record needs an acceptance block in its Closeout";

/// A change that re-applies the rules in full (R-83): a status change, a
/// criteria change or a changed acceptance block.
fn significant_change(before: &RecordView, after: &RecordView) -> bool {
    before.status != after.status
        || before.criteria.signature() != after.criteria.signature()
        || before
            .blocks()
            .iter()
            .map(|block| block.inner.clone())
            .collect::<Vec<_>>()
            != after
                .blocks()
                .iter()
                .map(|block| block.inner.clone())
                .collect::<Vec<_>>()
}

// ---------------------------------------------------------------------------
// Transitions
// ---------------------------------------------------------------------------

const TASK_TERMINAL: [&str; 2] = ["complete", "cancelled"];
const EPIC_OPEN: [&str; 4] = ["draft", "planning", "in_progress", "blocked"];

fn is_terminal(record: &RecordView, status: &str) -> bool {
    match record.kind {
        RecordKind::Task => TASK_TERMINAL.contains(&status),
        RecordKind::Epic => matches!(status, "complete" | "cancelled" | "archived"),
        RecordKind::Spec => false,
    }
}

/// At most one open task owns direct release work (SPC-013 R-120): a
/// second open `role: release-integration` holder is refused, naming the
/// other.
fn release_role_problem(record: &RecordView, graph: &Graph) -> Option<String> {
    let open = |task: &RecordView| {
        task.role.as_deref() == Some(super::release_line::RELEASE_ROLE)
            && !TASK_TERMINAL.contains(&task.status.as_str())
    };
    if !open(record) {
        return None;
    }
    let others: Vec<&str> = graph
        .tasks()
        .filter(|task| task.id != record.id && open(task))
        .map(|task| task.id.as_str())
        .collect();
    (!others.is_empty()).then(|| {
        format!(
            "{} and {} are both open with `role: {}`; one open task owns direct release work",
            record.id,
            others.join(", "),
            super::release_line::RELEASE_ROLE
        )
    })
}

/// A new completion of an already complete task must retain its old review.
/// An equal active block still counts when the archived history changes.
pub(super) fn is_recompletion(before: Option<&RecordView>, after: &RecordView) -> bool {
    if before.is_some_and(|old| super::redaction::preserves(old, after).is_ok()) {
        return false;
    }
    let blocks = |record: &RecordView| {
        record
            .superseded_blocks()
            .into_iter()
            .map(|block| block.inner)
            .collect::<Vec<_>>()
    };
    after.kind == RecordKind::Task
        && after.status == "complete"
        && before.is_some_and(|old| {
            old.status == "complete"
                && (blocks(old) != blocks(after)
                    || reopen_reasons(&old.body) != reopen_reasons(&after.body))
        })
}

/// Whether moving `before` to `after` is a legal transition (R-30, R-32).
fn transition_problems(before: Option<&RecordView>, after: &RecordView) -> Vec<String> {
    let to = after.status.as_str();
    let from = before.map_or(
        match after.kind {
            RecordKind::Task => "todo",
            RecordKind::Epic | RecordKind::Spec => "draft",
        },
        |record| record.status.as_str(),
    );
    if from == to {
        return if is_recompletion(before, after) {
            reopen_problems(before, after)
        } else {
            Vec::new()
        };
    }
    let allowed = match after.kind {
        RecordKind::Task => task_transition_allowed(from, to),
        RecordKind::Epic => epic_transition_allowed(from, to),
        RecordKind::Spec => spec_transition_allowed(from, to),
    };
    let mut problems = match allowed {
        Ok(()) => Vec::new(),
        Err(reason) => vec![format!("status {from} -> {to} is refused: {reason}")],
    };
    if after.kind == RecordKind::Task && from == "complete" && to == "todo" {
        problems.extend(reopen_problems(before, after));
    }
    // Approval attests that the questions were reviewed and settled, so it
    // reads the structured list and never infers it from a missing field
    // (TSK-135). A spec approved before the field existed stays readable.
    if after.kind == RecordKind::Spec
        && to == "approved"
        && matches!(after.open_questions, Ok(None))
    {
        problems.push(
            "approving a spec needs its `open_questions` frontmatter list: resolve the questions the `## Open questions` prose still raises, then add `open_questions: []` (or list any that stay open)"
                .into(),
        );
    }
    problems
}

pub(super) fn task_transition_allowed(from: &str, to: &str) -> Result<(), &'static str> {
    // `in_progress` stays readable; it is the legacy spelling of `todo`.
    let from = if from == "in_progress" { "todo" } else { from };
    match (from, to) {
        (_, "in_progress") => {
            Err("in_progress is no longer written; active work is derived from the branch")
        }
        ("todo", "todo" | "blocked" | "complete" | "cancelled")
        | ("blocked", "todo" | "cancelled")
        | ("complete", "todo") => Ok(()),
        ("cancelled", _) => Err("a cancelled task is terminal"),
        ("complete", _) => Err("a complete task only reopens to todo"),
        ("blocked", "complete") => Err("unblock to todo before completing"),
        _ => Err("not a task transition"),
    }
}

pub(super) fn epic_transition_allowed(from: &str, to: &str) -> Result<(), &'static str> {
    let open = |status: &str| EPIC_OPEN.contains(&status);
    match (from, to) {
        (from, to) if open(from) && (open(to) || matches!(to, "complete" | "cancelled")) => Ok(()),
        ("complete" | "cancelled", "archived") => Ok(()),
        ("archived", _) => Err("an archived epic is final"),
        ("complete" | "cancelled", _) => Err("a closed epic only moves to archived"),
        _ => Err("not an epic transition"),
    }
}

pub(super) fn spec_transition_allowed(from: &str, to: &str) -> Result<(), &'static str> {
    match (from, to) {
        ("draft", "approved") | ("approved" | "implemented", "superseded") => Ok(()),
        (_, "implemented") => Err("implemented is derived from the consumers and never written"),
        ("approved" | "implemented", "draft") => {
            Err("approved never returns to draft: amend it in place in a planning change until it is implemented; once it is implemented, a changed contract is a new spec")
        }
        ("draft", "superseded") => Err("only an approved spec is superseded"),
        ("superseded", _) => Err("a superseded spec is final"),
        _ => Err("not a spec transition"),
    }
}

/// Reopening keeps the old acceptance block, marked superseded with the
/// reopen reason (R-30). A task completed before the migration has no block
/// to keep; it records the reason as a Closeout line `- reopened: <reason>`
/// and no block is invented.
pub(super) fn reopen_problems(before: Option<&RecordView>, after: &RecordView) -> Vec<String> {
    reopen_problems_after(before, &[], after)
}

/// [`reopen_problems`] for a completion `before` that the history made after
/// `earlier`: the completions, oldest first, that the history made before
/// `before`'s active block and that `before`'s own archive does not hold. An
/// acceptance block edited in place while complete is a completion of its
/// own (SPC-013 R-119: each completion an occurrence, a commit that
/// introduced it), and the edit archived nothing, so the reopen archives
/// those completions first, in the order they were made, then `before`'s
/// active block. Empty `earlier` is the plain rule.
pub(super) fn reopen_problems_after(
    before: Option<&RecordView>,
    earlier: &[AcceptanceBlock],
    after: &RecordView,
) -> Vec<String> {
    let mut problems = Vec::new();
    if after.status != "complete" && !after.active_blocks().is_empty() {
        problems
            .push("a reopened task keeps no active acceptance block; mark it superseded".into());
    }
    if after.status == "complete"
        && before.is_some_and(|old| old.criteria.signature() != after.criteria.signature())
    {
        problems.push(super::acceptance::REOPENED_CRITERIA.into());
    }
    if before.is_some_and(|record| record.active_blocks().is_empty()) {
        let old = before.map_or(0, |record| reopen_reasons(&record.body).len());
        if reopen_reasons(&after.body).len() <= old {
            problems.push(
                "reopening a task completed without an acceptance block needs a Closeout line `- reopened: <reason>`"
                    .into(),
            );
        }
        return problems;
    }
    // One chronological archive (TSK-340, issue #217): the blocks `before`
    // archived stay first, in order and with their provenance, and the
    // first block this change archives is `before`'s active one. A later
    // reopen and re-completion in the same range follow it. So the record
    // `task status` compares with (the branch's last completion) and the
    // one CI compares with (the anchored target, possibly an earlier
    // completion) accept the same archive.
    let old_archive = before
        .map(RecordView::superseded_blocks)
        .unwrap_or_default();
    let superseded = after.superseded_blocks();
    let old_active = before.and_then(|record| record.active_blocks().into_iter().next());
    // An archived block stays byte for byte; only a validated redaction
    // (`redaction::preserves`) may reword it, keeping its provenance.
    let redacted = before.is_some_and(|old| super::redaction::preserves(old, after).is_ok());
    let in_order = superseded.len() >= old_archive.len()
        && old_archive.iter().zip(&superseded).all(|(old, new)| {
            if redacted {
                same_provenance(old, new)
            } else {
                old.inner == new.inner
            }
        });
    let first = old_archive.len() + earlier.len();
    let kept = superseded.len() > first
        && superseded.iter().all(|block| block.parsed.is_ok())
        && earlier
            .iter()
            .zip(&superseded[old_archive.len()..])
            .all(|(made, archived)| same_completion(made, archived))
        && old_active
            .as_ref()
            .is_none_or(|old| same_block_content(old, &superseded[first]));
    if !in_order {
        problems.push(
            "the `acceptance_superseded:` blocks stay as they were archived, in chronological order and unchanged (only a validated redaction rewords one); a reopen appends the block it archives after them"
                .into(),
        );
    } else if !kept {
        problems.push(
            "reopening needs the old acceptance block kept under `acceptance_superseded:` with the reopen reason"
                .into(),
        );
    }
    problems
}

/// Whether a redacted archived block keeps its provenance: the reviewed
/// commit, the review reference and the reopen reason. A redaction may
/// reword evidence but never these (`redaction::preserves`).
fn same_provenance(old: &FencedAcceptance, new: &FencedAcceptance) -> bool {
    match (&old.parsed, &new.parsed) {
        (Ok(old), Ok(new)) => {
            old.superseded == new.superseded
                && old.reviewed == new.reviewed
                && old.review == new.review
                && old.reason == new.reason
        }
        _ => false,
    }
}

fn same_block_content(old: &FencedAcceptance, new: &FencedAcceptance) -> bool {
    match &old.parsed {
        Ok(old) => same_completion(old, new),
        Err(_) => false,
    }
}

/// Whether the archived block `new` holds the completion `made`: the same
/// block apart from the superseded mark and its reopen reason.
fn same_completion(made: &AcceptanceBlock, new: &FencedAcceptance) -> bool {
    match &new.parsed {
        Ok(new) => {
            let mut new = new.clone();
            new.superseded = false;
            new.reason = None;
            *made == new
        }
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// State rules
// ---------------------------------------------------------------------------

/// What the record's current status requires (R-30, R-32, R-33, R-50, R-60).
///
/// `historical` says the record was already complete at the migration
/// baseline and has had no transition or criteria change since (R-83).
pub(crate) fn state_problems(
    record: &RecordView,
    graph: &Graph,
    is_new: bool,
    historical: bool,
) -> Vec<LifecycleProblem> {
    let mut problems = Vec::new();
    if !record.is_legacy() && record.kind != RecordKind::Spec {
        problems.extend(
            record
                .criteria
                .errors
                .iter()
                .cloned()
                .map(LifecycleProblem::State),
        );
        if is_new && record.criteria.uses_checkboxes() {
            problems.push(LifecycleProblem::Shape(
                "new records list criteria as `- AC-n <criterion>` without a checkbox".into(),
            ));
        }
    }
    match record.kind {
        RecordKind::Task => problems.extend(task_state_problems(record, graph, historical)),
        RecordKind::Epic => problems.extend(epic_state_problems(record, graph)),
        RecordKind::Spec => {
            match &record.open_questions {
                Err(message) => problems.push(LifecycleProblem::State(message.clone())),
                Ok(Some(open)) if record.status == "approved" && !open.is_empty() => {
                    problems.push(LifecycleProblem::State(format!(
                        "an approved spec leaves no open question; still open: {}",
                        open.join("; ")
                    )));
                }
                Ok(_) => {}
            }
            if record.status == "implemented" && is_new {
                problems.push(LifecycleProblem::State(
                    "`implemented` is derived and is refused as a written value on a spec created after the migration baseline"
                        .into(),
                ));
            }
        }
    }
    problems
}

fn task_state_problems(
    task: &RecordView,
    graph: &Graph,
    historical: bool,
) -> Vec<LifecycleProblem> {
    let mut problems = Vec::new();
    match task.status.as_str() {
        "blocked" => match parse_blocker(&task.body) {
            None => problems.push(LifecycleProblem::Shape(
                "a blocked task needs a `## Blocker` with reason, owner and revisit".into(),
            )),
            Some(blocker) => {
                let missing = blocker.missing();
                if !missing.is_empty() {
                    problems.push(LifecycleProblem::Shape(format!(
                        "the Blocker is missing {}",
                        missing.join(", ")
                    )));
                }
            }
        },
        "cancelled" => problems.extend(cancellation_problems(task)),
        "complete" if !task.is_legacy() => {
            problems.extend(
                completion_problems(task, historical)
                    .into_iter()
                    .map(LifecycleProblem::State),
            );
            for (spec, successor) in superseded_specs(task, graph) {
                problems.push(LifecycleProblem::State(format!(
                    "acceptance cannot cite superseded spec {spec}; move the task to {successor}"
                )));
            }
        }
        _ => {}
    }
    for block in task.superseded_blocks() {
        if let Err(error) = &block.parsed {
            problems.push(LifecycleProblem::State(format!(
                "superseded acceptance block: {error}"
            )));
        }
    }
    problems
}

fn cancellation_problems(record: &RecordView) -> Vec<LifecycleProblem> {
    let missing = parse_cancellation(&record.body).missing();
    if missing.is_empty() {
        Vec::new()
    } else {
        vec![LifecycleProblem::Shape(format!(
            "a cancelled record needs Closeout lines `- cancelled: <reason>` and `- scope: <where the scope went>` (missing {})",
            missing.join(", ")
        ))]
    }
}

/// A complete task carries one active acceptance block that passes the
/// structural rules of R-60. A task completed before the migration baseline
/// may instead carry the historical form of R-101: its evidence is gone, so
/// the Closeout says so and names the landing merge, and nothing is
/// reconstructed.
fn completion_problems(record: &RecordView, historical: bool) -> Vec<String> {
    let active = record.active_blocks();
    match active.as_slice() {
        [] if historical && historical_acceptance(&record.body).is_some() => Vec::new(),
        [] if historical => vec![
            "a complete record needs an acceptance block in its Closeout, or, completed before the migration baseline, an item `- acceptance: historical evidence unavailable; ...` that names the landing merge as merge `<sha>`"
                .into(),
        ],
        [] => vec!["a complete record needs an acceptance block in its Closeout".into()],
        [block] => match &block.parsed {
            Ok(parsed) => check_acceptance(parsed, &record.criteria.items),
            Err(error) => vec![error.to_string()],
        },
        _ => vec!["one acceptance block per completion; mark older blocks superseded".into()],
    }
}

fn consumed_specs(task: &RecordView, graph: &Graph) -> Vec<String> {
    let mut specs = task
        .epic_id
        .as_deref()
        .and_then(|epic| graph.get(epic, RecordKind::Epic))
        .map_or_else(Vec::new, |epic| epic.specs.clone());
    for spec in &task.specs {
        if !specs.contains(spec) {
            specs.push(spec.clone());
        }
    }
    specs
}

/// The consumed specs of a task that are superseded, with their successor.
/// Acceptance that cites one is invalidated (R-32) until the task is
/// reconciled with the successor.
fn superseded_specs(task: &RecordView, graph: &Graph) -> Vec<(String, String)> {
    consumed_specs(task, graph)
        .into_iter()
        .filter_map(|spec| {
            let record = graph.get(&spec, RecordKind::Spec)?;
            (record.status == "superseded").then(|| {
                let successor = record
                    .superseded_by
                    .clone()
                    .unwrap_or_else(|| "its successor".into());
                (spec, successor)
            })
        })
        .collect()
}

fn epic_state_problems(epic: &RecordView, graph: &Graph) -> Vec<LifecycleProblem> {
    match epic.status.as_str() {
        "complete" => epic_close_problems(epic, graph)
            .into_iter()
            .map(LifecycleProblem::State)
            .collect(),
        "cancelled" => cancellation_problems(epic),
        _ => Vec::new(),
    }
}

/// R-33: every task terminal, every epic criterion verified (on the journey
/// for a journey criterion), every consumed spec implemented in the
/// candidate state or still consumed by another open consumer.
fn epic_close_problems(epic: &RecordView, graph: &Graph) -> Vec<String> {
    let mut problems = Vec::new();
    let open: Vec<&str> = graph
        .tasks()
        .filter(|task| task.epic_id.as_deref() == Some(epic.id.as_str()))
        .filter(|task| !is_terminal(task, &task.status))
        .map(|task| task.id.as_str())
        .collect();
    if !open.is_empty() {
        problems.push(format!(
            "epic close needs every task terminal; open: {}",
            open.join(", ")
        ));
    }
    let own_block = epic_own_block(epic, graph, &mut problems);
    for criterion in &epic.criteria.items {
        if let Err(reason) = epic_criterion_verified(epic, criterion, graph, own_block.as_ref()) {
            problems.push(format!(
                "epic criterion {} is unverified: {reason}",
                criterion.id
            ));
        }
    }
    for spec_id in &epic.specs {
        let Some(spec) = graph.get(spec_id, RecordKind::Spec) else {
            continue;
        };
        if derived_spec_state(spec, graph, Some(&epic.id)) == SpecState::Implemented {
            continue;
        }
        let other_open = graph
            .consumers(spec_id)
            .into_iter()
            .any(|consumer| consumer.id != epic.id && !is_terminal(consumer, &consumer.status));
        if !other_open {
            problems.push(format!(
                "consumed spec {spec_id} would not be implemented and has no other open consumer"
            ));
        }
    }
    problems
}

fn serving_tasks<'g>(
    epic: &RecordView,
    criterion: &Criterion,
    graph: &'g Graph,
) -> Vec<(&'g RecordView, &'g Criterion)> {
    graph
        .tasks()
        .flat_map(|task| task.criteria.items.iter().map(move |item| (task, item)))
        .filter(|(_, item)| item.serves() == Some((epic.id.clone(), criterion.id.clone())))
        .collect()
}

/// A legacy ticked checkbox still verifies an ordinary criterion; a journey
/// criterion always needs journey evidence.
fn ticked_ordinary(criterion: &Criterion) -> bool {
    criterion.checkbox == Some(true) && !criterion.is_journey()
}

/// Whether every task serving `criterion` is cancelled. A cancelled child
/// never satisfies the epic's outcome (R-33).
fn served_only_by_cancelled(epic: &RecordView, criterion: &Criterion, graph: &Graph) -> bool {
    let serving = serving_tasks(epic, criterion, graph);
    !serving.is_empty() && serving.iter().all(|(task, _)| task.status == "cancelled")
}

/// Whether the epic's own acceptance block proves `criterion`, as it does an
/// unserved one: it is served only by cancelled tasks and is not observable
/// only after release. An `(after release)` criterion has no open serving
/// task to defer to (R-62), so the block alone never closes it.
fn proven_by_own_block_after_cancellation(
    epic: &RecordView,
    criterion: &Criterion,
    graph: &Graph,
) -> bool {
    !criterion.is_after_release() && served_only_by_cancelled(epic, criterion, graph)
}

/// Whether a task serving `criterion` has verified it: a complete task with
/// no superseded spec whose block records `verified` or `waived` for the
/// serving criterion (and, for a journey criterion, a verified journey).
fn serving_verified(
    criterion: &Criterion,
    serving: &[(&RecordView, &Criterion)],
    graph: &Graph,
) -> bool {
    serving.iter().any(|(task, item)| {
        task.status == "complete"
            && superseded_specs(task, graph).is_empty()
            && task.active_blocks().first().is_some_and(|block| {
                block.parsed.as_ref().is_ok_and(|parsed| {
                    let result_ok = parsed.criteria.iter().any(|(id, result)| {
                        *id == item.id && matches!(result.outcome.as_str(), "verified" | "waived")
                    });
                    let journey_ok =
                        !criterion.is_journey() || outcome_word(&parsed.journey) == "verified";
                    result_ok && journey_ok
                })
            })
    })
}

/// Whether `criterion` is observable only after release and is served by a
/// task that has not verified it. Such a criterion is closed by the epic's
/// own `deferred` line naming a serving follow-up task (R-62), because its
/// natural follow-up can only run once the epic has landed.
fn awaits_follow_up(epic: &RecordView, criterion: &Criterion, graph: &Graph) -> bool {
    let serving = serving_tasks(epic, criterion, graph);
    criterion.is_after_release()
        && !serving.is_empty()
        && !served_only_by_cancelled(epic, criterion, graph)
        && !serving_verified(criterion, &serving, graph)
}

/// The epic's own acceptance block, when it is the one active block and it
/// passes the structural rules of R-60 for the criteria it must prove: those
/// no task serves, unless a legacy tick verifies them, those served only by
/// cancelled tasks, which a tick never verifies (an after-release one is
/// refused whatever the block says), and the after-release
/// criteria a task serves but has not verified, which the block defers.
/// Problems with it are reported, and an invalid block proves nothing.
fn epic_own_block(
    epic: &RecordView,
    graph: &Graph,
    problems: &mut Vec<String>,
) -> Option<AcceptanceBlock> {
    let required: Vec<Criterion> = epic
        .criteria
        .items
        .iter()
        .filter(|criterion| {
            proven_by_own_block_after_cancellation(epic, criterion, graph)
                || awaits_follow_up(epic, criterion, graph)
                || (serving_tasks(epic, criterion, graph).is_empty() && !ticked_ordinary(criterion))
        })
        .cloned()
        .collect();
    let active = epic.active_blocks();
    let block = match active.as_slice() {
        [] => return None,
        [block] => block,
        _ => {
            problems
                .push("one acceptance block per completion; mark older blocks superseded".into());
            return None;
        }
    };
    match &block.parsed {
        Ok(parsed) => {
            let issues = check_block(parsed, &required, &epic.criteria.items);
            if issues.is_empty() {
                Some(parsed.clone())
            } else {
                problems.extend(
                    issues
                        .into_iter()
                        .map(|issue| format!("epic acceptance block: {issue}")),
                );
                None
            }
        }
        Err(error) => {
            problems.push(error.to_string());
            None
        }
    }
}

/// R-62 for a criterion a task serves: the epic's own block records it as
/// `deferred` and its `follow-up` names a serving task that is still open.
/// A complete follow-up has decided the criterion by its own result and a
/// cancelled one never will, so neither stands in for the deferral. The
/// block's structure, including the follow-up being listed in `follow_ups`,
/// was checked when the block was accepted as `own_block`.
fn deferred_to_open_follow_up(
    criterion: &Criterion,
    serving: &[(&RecordView, &Criterion)],
    own_block: Option<&AcceptanceBlock>,
) -> bool {
    criterion.is_after_release()
        && own_block
            .and_then(|block| block.criteria.iter().find(|(id, _)| *id == criterion.id))
            .filter(|(_, result)| result.outcome == "deferred")
            .and_then(|(_, result)| deferred_follow_up(result))
            .is_some_and(|follow_up| {
                serving.iter().any(|(task, _)| {
                    task.id == follow_up
                        && !matches!(task.status.as_str(), "complete" | "cancelled")
                })
            })
}

fn epic_criterion_verified(
    epic: &RecordView,
    criterion: &Criterion,
    graph: &Graph,
    own_block: Option<&AcceptanceBlock>,
) -> Result<(), String> {
    let serving = serving_tasks(epic, criterion, graph);
    if !serving.is_empty() {
        if proven_by_own_block_after_cancellation(epic, criterion, graph) {
            // A valid own block was checked against every criterion served
            // only by cancelled tasks; cancelling a task proves nothing.
            return if own_block.is_some() {
                Ok(())
            } else {
                Err("served only by cancelled tasks, and the epic has no valid acceptance block verifying it".into())
            };
        }
        // An after-release criterion whose serving tasks are all cancelled
        // falls through: no serving task is open, so no deferral stands.
        if serving_verified(criterion, &serving, graph)
            || deferred_to_open_follow_up(criterion, &serving, own_block)
        {
            return Ok(());
        }
        return Err(
            if serving.iter().any(|(task, _)| {
                task.status == "complete" && !superseded_specs(task, graph).is_empty()
            }) {
                "its serving task's acceptance cites a superseded spec; reconcile the task with the successor".into()
            } else if criterion.is_after_release() {
                "no complete serving task verified it, and the epic's acceptance block does not defer it to an open serving task (`deferred | owner: <who>; window: <when>; follow-up: TSK-NNN`, the follow-up serving this criterion and listed in `follow_ups`)".into()
            } else {
                "no complete serving task verified it".into()
            },
        );
    }
    if ticked_ordinary(criterion) || own_block.is_some() {
        // A valid own block was checked against every unserved criterion.
        return Ok(());
    }
    Err(if criterion.is_journey() {
        "no task serves it and the epic has no valid acceptance block verifying the journey".into()
    } else {
        "no task serves it and the epic has no valid acceptance block".into()
    })
}

/// The derived spec state of R-51.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecState {
    /// Approved, every consumer terminal and at least one complete.
    Implemented,
    /// No consumer, or every consumer cancelled.
    NoDeliveringConsumer,
    Open,
}

fn derived_spec_state(spec: &RecordView, graph: &Graph, closing_epic: Option<&str>) -> SpecState {
    let consumers = graph.consumers(&spec.id);
    let status = |consumer: &RecordView| -> String {
        if Some(consumer.id.as_str()) == closing_epic {
            "complete".to_string()
        } else {
            consumer.status.clone()
        }
    };
    if consumers
        .iter()
        .all(|consumer| status(consumer) == "cancelled")
    {
        return SpecState::NoDeliveringConsumer;
    }
    let all_terminal = consumers
        .iter()
        .all(|consumer| is_terminal(consumer, &status(consumer)));
    let any_complete = consumers
        .iter()
        .any(|consumer| status(consumer) == "complete");
    if matches!(spec.status.as_str(), "approved" | "implemented") && all_terminal && any_complete {
        SpecState::Implemented
    } else {
        SpecState::Open
    }
}

/// The derived state of a spec in a graph (R-51).
#[must_use]
pub fn spec_state(graph: &Graph, spec_id: &str) -> Option<SpecState> {
    graph
        .get(spec_id, RecordKind::Spec)
        .map(|spec| derived_spec_state(spec, graph, None))
}

/// Supersession links (R-32). Relationship errors are never grandfathered.
fn relationship_problems(record: &RecordView, graph: &Graph) -> Vec<String> {
    let mut problems = Vec::new();
    if record.kind == RecordKind::Task {
        problems.extend(release_role_problem(record, graph));
    }
    if record.kind != RecordKind::Spec {
        return problems;
    }
    if record.supersedes.contains(&record.id) {
        problems.push("a spec cannot supersede itself".into());
    }
    if record.superseded_by.as_deref() == Some(record.id.as_str()) {
        problems
            .push("a spec cannot be superseded by itself; a shipped contract is not reopened; a new spec carries changes".into());
    } else if supersession_cycle(record, graph) {
        problems.push(
            "the `superseded_by` chain returns to this spec; supersession cannot cycle".into(),
        );
    }
    for old in &record.supersedes {
        match graph.get(old, RecordKind::Spec) {
            None => problems.push(format!("supersedes missing spec {old}")),
            Some(previous) => {
                if previous.superseded_by.as_deref() != Some(record.id.as_str())
                    || previous.status != "superseded"
                {
                    problems.push(format!(
                        "supersedes {old}, which must be `superseded` with `superseded_by: {}` in the same change",
                        record.id
                    ));
                }
            }
        }
    }
    match (&record.superseded_by, record.status.as_str()) {
        (None, "superseded") => {
            problems.push("a superseded spec names its successor in `superseded_by`".into());
        }
        (Some(next), status) => {
            if status != "superseded" {
                problems.push(format!("`superseded_by` is set but status is {status}"));
            }
            match graph.get(next, RecordKind::Spec) {
                None => problems.push(format!("superseded_by names missing spec {next}")),
                Some(successor) if !successor.supersedes.contains(&record.id) => {
                    problems.push(format!(
                        "successor {next} does not list `supersedes: [{}]`",
                        record.id
                    ));
                }
                Some(_) => {}
            }
        }
        (None, _) => {}
    }
    problems
}

/// Whether following `superseded_by` from `record` returns to it.
fn supersession_cycle(record: &RecordView, graph: &Graph) -> bool {
    let mut next = record.superseded_by.clone();
    for _ in 0..=graph.records.len() {
        match next {
            Some(id) if id == record.id => return true,
            Some(id) => {
                next = graph
                    .get(&id, RecordKind::Spec)
                    .and_then(|spec| spec.superseded_by.clone());
            }
            None => return false,
        }
    }
    false
}

/// The rules of R-32 that need the change itself: approval and supersession
/// travel in a planning-only change, and supersession adds its successor.
fn context_problems(
    before: Option<&RecordView>,
    after: &RecordView,
    context: ChangeContext<'_>,
) -> Vec<String> {
    let mut problems = Vec::new();
    let to = after.status.as_str();
    let moved = before.is_none_or(|record| record.status != to);
    if after.kind != RecordKind::Spec || !moved || !matches!(to, "approved" | "superseded") {
        return problems;
    }
    if let Some(landing) = context
        .brought
        .and_then(|brought| brought.approvals.get(&after.id))
    {
        // Brought from a line: judged where it landed there.
        problems.extend(landing.iter().cloned());
    } else if let Some(paths) = context.changed_paths {
        let product: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|path| !super::classify::is_planning_path(path))
            .collect();
        if !product.is_empty() {
            problems.push(format!(
                "a spec becomes {to} only in a planning-only change (project-management/ and docs/plan/); this change also touches {}",
                product
                    .iter()
                    .map(|path| crate::git::display_key(path))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    if to == "superseded" {
        if let (Some(base), Some(successor)) = (context.base, after.superseded_by.as_deref()) {
            if base.records.contains_key(successor) {
                problems.push(format!(
                    "the successor {successor} already existed before this change; supersession adds a new spec revision in the same change"
                ));
            }
        }
    }
    problems
}

/// Whether two record texts say the same thing. Line endings do not count:
/// a Windows checkout with `core.autocrlf` writes CRLF where the commit
/// holds LF, and that changes no word of a contract.
fn same_text(a: &str, b: &str) -> bool {
    a == b || a.replace("\r\n", "\n") == b.replace("\r\n", "\n")
}

/// Whether `spec` is implemented in `graph`: written `implemented` by a
/// legacy record, or derived from its consumers (R-51).
fn implemented_in(spec: &RecordView, graph: &Graph) -> bool {
    spec.status == "implemented" || derived_spec_state(spec, graph, None) == SpecState::Implemented
}

/// A spec that shipped is frozen (TSK-169): until it is implemented an
/// approved spec is amended in place; after that its text never changes.
/// It shipped when it is implemented in the tree before the change, so
/// reopening a consumer in the same change does not thaw it, or when a
/// judge that read its history found it implemented at an earlier commit
/// (`context.shipped`), so a later supersession or reopen does not either.
/// Only the text below the frontmatter is compared: status, supersession
/// links and a `uid` backfill are judged by their own rules.
fn frozen_spec_problems(
    before: Option<&RecordView>,
    after: &RecordView,
    context: ChangeContext<'_>,
) -> Vec<String> {
    let Some(before) = before.filter(|record| record.kind == RecordKind::Spec) else {
        return Vec::new();
    };
    if same_text(&before.body, &after.body) {
        return Vec::new();
    }
    let at_base = before.status == "implemented"
        || context.base.is_some_and(|base| {
            base.get(&before.id, RecordKind::Spec)
                .is_some_and(|spec| implemented_in(spec, base))
        });
    let in_history = context
        .shipped
        .is_some_and(|shipped| shipped.contains(&before.id));
    if !at_base && !in_history {
        return Vec::new();
    }
    vec![format!(
        "{id} was implemented, so its text is frozen: a changed contract is a new spec that lists `supersedes: [{id}]`, or an explicit superseding record",
        id = before.id
    )]
}

#[cfg(test)]
fn spec_shipped_in_history(
    repo: &Repository,
    tip: git2::Oid,
    spec_id: &str,
) -> Result<bool, String> {
    let spec_ids = BTreeSet::from([spec_id]);
    let history = shipped_in_history(repo, tip, &spec_ids)?;
    let relevant = history
        .relevant_by_spec
        .get(spec_id)
        .cloned()
        .unwrap_or_default();
    let mut parsed = HashMap::new();
    implemented_at_a_commit_cached(repo, &history.commits, &relevant, spec_id, &mut parsed)
}

/// The specs a range changes the text of that shipped at an earlier commit
/// of `base`'s history but are not implemented at `base` itself, with a
/// problem for each spec whose history cannot be read (TSK-169).
///
/// Shares a single full-history `git log --raw -z` walk and blob parse cache
/// across every candidate spec in the range (TSK-1760).
fn shipped_specs(
    repo: &Repository,
    base: &str,
    before: &Graph,
    after: &Graph,
) -> (BTreeSet<String>, Vec<(String, String)>) {
    let mut shipped = BTreeSet::new();
    let mut problems = Vec::new();
    let candidates: Vec<&RecordView> = after
        .records
        .values()
        .filter(|record| {
            let Some(old) = before.get(&record.id, RecordKind::Spec) else {
                return false;
            };
            record.kind == RecordKind::Spec
                && !same_text(&old.body, &record.body)
                && !implemented_in(old, before)
        })
        .collect();
    if candidates.is_empty() {
        return (shipped, problems);
    }
    let tip = match resolve_commit(repo, base)
        .and_then(|tip| tip.ok_or_else(|| format!("no commit at spec history base {base}")))
    {
        Ok(tip) => tip,
        Err(error) => {
            for record in candidates {
                problems.push((
                    record.path.clone(),
                    format!(
                        "cannot read the history of {} to check whether it shipped: {error}",
                        record.id
                    ),
                ));
            }
            return (shipped, problems);
        }
    };
    let spec_ids: BTreeSet<&str> = candidates.iter().map(|record| record.id.as_str()).collect();
    let history = match shipped_in_history(repo, tip, &spec_ids) {
        Ok(history) => history,
        Err(error) => {
            for record in candidates {
                problems.push((
                    record.path.clone(),
                    format!(
                        "cannot read the history of {} to check whether it shipped: {error}",
                        record.id
                    ),
                ));
            }
            return (shipped, problems);
        }
    };
    let mut parsed_views: HashMap<git2::Oid, RecordView> = HashMap::new();
    for record in candidates {
        let relevant = history
            .relevant_by_spec
            .get(&record.id)
            .cloned()
            .unwrap_or_default();
        match implemented_at_a_commit_cached(
            repo,
            &history.commits,
            &relevant,
            &record.id,
            &mut parsed_views,
        ) {
            Ok(true) => {
                shipped.insert(record.id.clone());
            }
            Ok(false) => {}
            Err(error) => problems.push((
                record.path.clone(),
                format!(
                    "cannot read the history of {} to check whether it shipped: {error}",
                    record.id
                ),
            )),
        }
    }
    (shipped, problems)
}

struct ShippedHistoryIndex {
    commits: Vec<(git2::Oid, Vec<String>)>,
    relevant_by_spec: HashMap<String, BTreeSet<String>>,
}

/// One `git log --raw -z` pass for all candidate specs in `spec_ids`, parsing
/// each distinct record blob once.
fn shipped_in_history(
    repo: &Repository,
    tip: git2::Oid,
    spec_ids: &BTreeSet<&str>,
) -> Result<ShippedHistoryIndex, String> {
    let message = |error: git2::Error| error.message().to_string();
    let root = repo.workdir().unwrap_or(repo.path());
    history::check_command(root)?;
    let output = history::command()
        .current_dir(root)
        .arg("--git-dir")
        .arg(repo.path())
        .args([
            "log",
            "--no-renames",
            "--full-history",
            "--diff-merges=first-parent",
            "--raw",
            "-z",
            "--no-abbrev",
            "--format=commit %H",
        ])
        .arg(tip.to_string())
        .args(["--", "project-management/"])
        .output()
        .map_err(|error| format!("git log: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let mut commits: Vec<(git2::Oid, Vec<String>)> = Vec::new();
    let mut matched_by_blob: HashMap<git2::Oid, Vec<String>> = HashMap::new();
    let mut relevant_by_spec: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut fields = output.stdout.split(|byte| *byte == 0);
    while let Some(field) = fields.next() {
        let field = std::str::from_utf8(field)
            .map_err(|error| format!("cannot decode git log metadata: {error}"))?;
        let field = field.strip_prefix('\n').unwrap_or(field);
        if let Some(hash) = field.strip_prefix("commit ") {
            commits.push((
                git2::Oid::from_str(hash.strip_suffix('\n').unwrap_or(hash)).map_err(message)?,
                Vec::new(),
            ));
            continue;
        }
        let Some(meta) = field.strip_prefix(':') else {
            continue;
        };
        let Some(path) = fields.next() else {
            break;
        };
        let path = GitName::from_bytes(path);
        let Some(path) = record_path_text(&path)? else {
            continue;
        };
        let Some(kind) = record_kind_for_tree_path(path) else {
            continue;
        };
        if let Some((_, paths)) = commits.last_mut() {
            paths.push(path.to_string());
        }
        let hash = meta.split(' ').nth(3).ok_or("git log omitted a blob id")?;
        let blob = git2::Oid::from_str(hash).map_err(message)?;
        if blob.is_zero() {
            continue;
        }
        let matched = if let Some(found) = matched_by_blob.get(&blob) {
            found.clone()
        } else {
            let object = repo.find_blob(blob).map_err(message)?;
            let content =
                std::str::from_utf8(object.content()).map_err(|error| error.to_string())?;
            let record = RecordView::parse(kind, path, content)?;
            let mut found = Vec::new();
            if spec_ids.contains(record.id.as_str()) {
                found.push(record.id.clone());
            }
            for spec in &record.specs {
                if spec_ids.contains(spec.as_str()) && !found.contains(spec) {
                    found.push(spec.clone());
                }
            }
            matched_by_blob.insert(blob, found.clone());
            found
        };
        for spec_id in matched {
            relevant_by_spec
                .entry(spec_id)
                .or_default()
                .insert(path.to_string());
        }
    }
    Ok(ShippedHistoryIndex {
        commits,
        relevant_by_spec,
    })
}

fn implemented_at_a_commit_cached(
    repo: &Repository,
    commits: &[(git2::Oid, Vec<String>)],
    relevant: &BTreeSet<String>,
    spec_id: &str,
    parsed: &mut HashMap<git2::Oid, RecordView>,
) -> Result<bool, String> {
    let message = |error: git2::Error| error.message().to_string();
    for (oid, paths) in commits {
        if !paths.iter().any(|path| relevant.contains(path)) {
            continue;
        }
        let tree = repo
            .find_commit(*oid)
            .and_then(|commit| commit.tree())
            .map_err(message)?;
        let mut graph = Graph::default();
        for path in relevant {
            let Some(kind) = record_kind_for_tree_path(path) else {
                continue;
            };
            let entry = match tree.get_path(Path::new(path)) {
                Ok(entry) => entry,
                Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
                Err(error) => return Err(message(error)),
            };
            let view = match parsed.entry(entry.id()) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(cached) => {
                    let blob = repo.find_blob(entry.id()).map_err(message)?;
                    let content =
                        std::str::from_utf8(blob.content()).map_err(|error| error.to_string())?;
                    cached.insert(RecordView::parse(kind, path, content)?)
                }
            };
            graph
                .records
                .entry(view.id.clone())
                .or_insert_with(|| view.clone());
        }
        if graph
            .get(spec_id, RecordKind::Spec)
            .is_some_and(|spec| implemented_in(spec, &graph))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------------------
// Judgements
// ---------------------------------------------------------------------------

/// Judge one record change: the verdict a verb and a hand edit share.
///
/// `before` is the record as it was (`None` when the change adds it), `graph`
/// is the whole tree after the change, and `context` what is known about the
/// change itself.
#[must_use]
pub fn judge_change(
    before: Option<&RecordView>,
    after: &RecordView,
    graph: &Graph,
    baseline: &Baseline,
    context: ChangeContext<'_>,
) -> Verdict {
    let mut verdict = Verdict::default();
    verdict.apply_state(
        Mode::Strict,
        &after.path,
        transition_problems(before, after),
    );
    verdict.apply_state(
        Mode::Strict,
        &after.path,
        context_problems(before, after, context),
    );
    if let Some(old) = context.base.and_then(|base| base.records.get(&after.id)) {
        if old.status == "complete"
            && after.kind == RecordKind::Task
            && (after.status == "todo"
                || (after.status == "complete"
                    && before.is_some_and(|record| record.status == "todo"))
                || is_recompletion(Some(old), after)
                || context.reopened.is_some_and(|ids| ids.contains(&after.id)))
        {
            verdict.apply_state(Mode::Strict, &after.path, reopen_problems(Some(old), after));
        }
    }
    verdict.apply_state(
        Mode::Strict,
        &after.path,
        frozen_spec_problems(before, after, context),
    );
    let reopened = baseline.reopened_since(after)
        || context
            .reopened
            .is_some_and(|reopened| reopened.contains(&after.id));
    let mode = if reopened || before.is_none_or(|old| significant_change(old, after)) {
        Mode::Strict
    } else {
        baseline.mode(after)
    };
    // A record the change adds is new whatever history the checkout has.
    let mut state = state_problems(
        after,
        graph,
        before.is_none() || baseline.is_new(after),
        mode != Mode::Strict && baseline.completed_before(after),
    );
    if context
        .brought
        .is_some_and(|brought| brought.legacy.contains_key(&after.id))
    {
        // Listed as information instead (SPC-013 R-120, TSK-140 AC-13).
        state.retain(|problem| {
            !matches!(problem, LifecycleProblem::State(message) if message.starts_with(NO_BLOCK))
        });
    }
    verdict.apply(mode, &after.path, state);
    if after.status == "complete" {
        if let Some(block) = super::acceptance::active_block(after) {
            verdict.warnings.extend(
                acceptance_warnings(&block, &after.criteria.items)
                    .into_iter()
                    .map(|message| {
                        Finding::new(
                            format!("{}: {message}", after.path),
                            remedy::ACCEPTANCE_EVIDENCE_GAP.remedy(),
                        )
                    }),
            );
        }
    }
    verdict.apply_state(
        Mode::Strict,
        &after.path,
        relationship_problems(after, graph),
    );
    verdict.sort();
    verdict
}

/// Judge every record a range changes, from `base` to `head` (a revision, or
/// the working tree when `None`). A record `base` lacks but a migration
/// baseline has is judged as a transition from each of its ancestry-latest
/// baseline copies, so a range whose base predates a baseline treats older
/// records as that baseline does. The baseline list is read from `base`
/// (see `range_baseline`).
///
/// # Errors
///
/// Returns a message when the repository or a revision cannot be read.
pub fn judge_range(repo_root: &Path, base: &str, head: Option<&str>) -> Result<Verdict, String> {
    let verdict = judge_range_against(repo_root, base, base, head, false, None)?;
    with_outcome_marker(verdict, repo_root, base, head)
}

/// `verdict` with the Outcome adoption marker's refusals added, judged
/// against `base`, which these callers name as the target branch itself
/// (TSK-435). `codeflow ci` judges the marker on its own, against the
/// target's tip it resolves, since its `base` can be any boundary.
fn with_outcome_marker(
    mut verdict: Verdict,
    repo_root: &Path,
    base: &str,
    head: Option<&str>,
) -> Result<Verdict, String> {
    verdict.add_state_errors(outcome_marker_errors(repo_root, base, head)?);
    verdict.sort();
    Ok(verdict)
}

/// [`judge_range`] with the records diffed from `base` and the governing
/// baseline list read from `target`, which differ for a pull request whose
/// branch forked before the target's current tip. `on_line` says the range
/// is a verified integration line (the caller proved it), whose landings
/// are judged one by one; any other range is judged whole.
#[allow(clippy::too_many_lines)] // Keep baseline, touched, status-step and spec checks in one range pass.
fn judge_range_against(
    repo_root: &Path,
    base: &str,
    target: &str,
    head: Option<&str>,
    on_line: bool,
    brought: Option<&Brought>,
) -> Result<Verdict, String> {
    // One history snapshot for every walk of this read-only judgment.
    let _judgment = history::judgment();
    let repo = Repository::discover(repo_root).map_err(|error| error.message().to_string())?;
    let target_commit = resolve_commit(&repo, target)?
        .ok_or_else(|| format!("cannot resolve {target} to a commit"))?;
    let mut blob_cache: HashMap<(RecordKind, git2::Oid), RecordView> = HashMap::new();
    let (baseline, notices) =
        range_baseline_cached(repo_root, &repo, target_commit, head, &mut blob_cache);
    let base_graph = Graph::from_revision_cached(&repo, base, &mut blob_cache)?;
    let after = match head {
        Some(head) => Graph::from_revision_cached(&repo, head, &mut blob_cache)?,
        None => Graph::from_worktree(repo_root)?,
    };
    // The tree before the change, with each record the base lacks taken
    // from a baseline copy, for the rules that read the surrounding records.
    let mut before = base_graph.clone();
    for id in after.records.keys() {
        if !before.records.contains_key(id) {
            if let Some(copy) = baseline.copies(id).first() {
                before.records.insert(id.clone(), (*copy).clone());
            }
        }
    }
    let paths = changed_paths(&repo, base, head)?;
    let touched = touched_in_range(&repo, base, head)?;
    let reopened = reopened_in_range(&repo, base, head, &after)?;
    let (shipped, history_problems) = shipped_specs(&repo, base, &before, &after);
    let context = ChangeContext {
        base: Some(&before),
        changed_paths: Some(&paths),
        reopened: Some(&reopened),
        brought,
        shipped: Some(&shipped),
    };
    let mut verdict = Verdict {
        notices,
        ..Verdict::default()
    };
    if let Some(brought) = brought {
        verdict.notices.extend(
            brought
                .legacy
                .values()
                .map(|notice| Finding::new(notice.clone(), remedy::RELEASE_LEGACY_RECORD.remedy())),
        );
    }
    for (path, problem) in history_problems {
        verdict.apply_state(Mode::Strict, &path, vec![problem]);
    }
    verdict.warnings.extend(baseline.warning());
    verdict.add_state_errors(baseline.errors());
    // Lazily build one shared status-step index (and tip graph for working-tree
    // runs) reused across every changed/touched record in this range (TSK-1760).
    let base_oid = resolve_commit(&repo, base).ok().flatten();
    let tip_oid = resolve_commit(&repo, head.unwrap_or("HEAD")).ok().flatten();
    let mut status_index: Option<Result<super::status_steps::StatusIndex<'_>, String>> = None;
    let tip_graph = if head.is_none() {
        tip_oid.and_then(|tip| {
            Graph::from_revision_cached(&repo, &tip.to_string(), &mut blob_cache).ok()
        })
    } else {
        None
    };
    for record in after.records.values() {
        if brought.is_some_and(|brought| brought.backfills.contains(&record.id)) {
            // A `uid` backfill landed on a line was judged there.
            continue;
        }
        let olds: Vec<&RecordView> = match base_graph.records.get(&record.id) {
            Some(old) if old.content == record.content && !reopened.contains(&record.id) => {
                // Unchanged at the endpoints, but changed by a commit of the
                // range: a status left and returned is judged step by step
                // (`todo -> cancelled -> todo`, TSK-1036 AC-7).
                if touched.contains(&record.path) {
                    let steps = range_steps_indexed(
                        &repo,
                        base_oid,
                        tip_oid,
                        head.is_none(),
                        tip_graph.as_ref(),
                        &mut status_index,
                        record,
                        Some(old),
                        false,
                    );
                    add_steps(&mut verdict, record, steps, None);
                }
                continue;
            }
            Some(old) => vec![old],
            None if baseline.is_legacy_blob(record) => continue,
            None => baseline.copies(&record.id),
        };
        // On a verified line, a spec approval landed by a merge is judged
        // by that landing's change, never by the whole line (R-32 on a
        // line). Any other range is judged whole, so a private merge inside
        // a task branch cannot manufacture the exception.
        let landing = if on_line {
            landing_paths(&repo, base, head, record)?
        } else {
            None
        };
        let context = match &landing {
            Some(paths) => ChangeContext {
                changed_paths: Some(paths),
                ..context
            },
            None => context,
        };
        let at_base = base_graph.records.get(&record.id);
        let steps = range_steps_indexed(
            &repo,
            base_oid,
            tip_oid,
            head.is_none(),
            tip_graph.as_ref(),
            &mut status_index,
            record,
            at_base,
            olds.is_empty(),
        );
        // The endpoints' status refusal, lifted when every step of the range
        // is read and legal (TSK-1036, issues #365, #400 and #424).
        let lifted = lifted_refusal(steps.as_ref(), at_base, record);
        let judged: Vec<Verdict> = if olds.is_empty() {
            vec![judge_change(None, record, &after, &baseline, context)]
        } else {
            olds.into_iter()
                .map(|old| judge_change(Some(old), record, &after, &baseline, context))
                .collect()
        };
        for one in judged {
            verdict
                .problems
                .extend(one.problems.into_iter().filter(|finding| {
                    lifted
                        .as_ref()
                        .is_none_or(|lifted| !finding.to_string().starts_with(lifted))
                }));
            verdict.warnings.extend(one.warnings);
        }
        add_steps(&mut verdict, record, steps, at_base);
    }
    verdict.sort();
    Ok(verdict)
}

/// The endpoints' status refusal of `record`, which a proven step judgment
/// lifts (TSK-1036, issues #365, #400 and #424), as the text it starts with.
fn lifted_refusal(
    steps: Option<&super::status_steps::Steps>,
    at_base: Option<&RecordView>,
    record: &RecordView,
) -> Option<String> {
    match (steps, at_base) {
        (Some(steps), Some(old)) if steps.proven && old.status != record.status => Some(format!(
            "{}: status {} -> {} is refused: ",
            record.path, old.status, record.status
        )),
        _ => None,
    }
}

/// Add the step judgment's refusals of `record`, and the removed Blocker
/// when the range unblocks it.
fn add_steps(
    verdict: &mut Verdict,
    record: &RecordView,
    steps: Option<super::status_steps::Steps>,
    at_base: Option<&RecordView>,
) {
    if let Some(steps) = steps {
        verdict.apply_state(Mode::Strict, &record.path, steps.problems);
    }
    if let Some(notice) = at_base.and_then(|old| unblock_notice(old, record)) {
        verdict.notices.push(notice);
    }
}

/// The `project-management` subtree OID of `commit`, or `None` when absent
/// or not a tree.
fn pm_tree_oid(repo: &Repository, commit: git2::Oid) -> Result<Option<git2::Oid>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|commit| commit.tree())
        .map_err(|error| error.to_string())?;
    Ok(tree
        .get_name("project-management")
        .filter(|entry| entry.kind() == Some(git2::ObjectType::Tree))
        .map(|entry| entry.id()))
}

/// The record paths any commit of `base..head` changes against any of its
/// parents (to `HEAD` when `head` is `None`), so a record whose endpoints
/// match but whose history in the range moved is still judged.
///
/// Compares only the `project-management` subtree OID on each parent edge,
/// skipping commits that leave `project-management/` unchanged in O(1).
fn touched_in_range(
    repo: &Repository,
    base: &str,
    head: Option<&str>,
) -> Result<BTreeSet<String>, String> {
    let resolve = |revision: &str| {
        resolve_commit(repo, revision)?.ok_or_else(|| format!("cannot resolve {revision}"))
    };
    let base = resolve(base)?;
    let tip = resolve(head.unwrap_or("HEAD"))?;
    let mut walk = history::revwalk(repo).map_err(|error| error.to_string())?;
    walk.push(tip)
        .and_then(|()| walk.hide(base))
        .map_err(|error| error.to_string())?;
    let mut pm_cache: HashMap<git2::Oid, Option<git2::Oid>> = HashMap::new();
    let mut pm_of = |oid: git2::Oid| -> Result<Option<git2::Oid>, String> {
        if let Some(&cached) = pm_cache.get(&oid) {
            return Ok(cached);
        }
        let pm = pm_tree_oid(repo, oid)?;
        pm_cache.insert(oid, pm);
        Ok(pm)
    };
    let mut touched = BTreeSet::new();
    let prefix = GitName::from_bytes(b"project-management").joined(b"/");
    for oid in walk {
        let oid = oid.map_err(|error| error.to_string())?;
        let commit = repo.find_commit(oid).map_err(|error| error.to_string())?;
        let commit_pm = pm_of(oid)?;
        for parent in history::parents(repo, &commit).map_err(|error| error.to_string())? {
            let parent_pm = pm_of(parent)?;
            if parent_pm == commit_pm {
                continue;
            }
            let parent_tree = parent_pm
                .map(|id| repo.find_tree(id))
                .transpose()
                .map_err(|error| error.to_string())?;
            let commit_tree = commit_pm
                .map(|id| repo.find_tree(id))
                .transpose()
                .map_err(|error| error.to_string())?;
            let diff = repo
                .diff_tree_to_tree(parent_tree.as_ref(), commit_tree.as_ref(), None)
                .map_err(|error| error.to_string())?;
            for rel in crate::git::diff_paths(&diff) {
                touched.insert(prefix.joined(rel.bytes()).storage_key());
            }
        }
    }
    Ok(touched)
}

/// The status steps of `record` over `base..tip` using a shared
/// [`super::status_steps::StatusIndex`] across all records of the range
/// (TSK-1760); when `working_tree` is true, the checkout's uncommitted change
/// from `HEAD` is judged as one more step using the same index.
#[allow(clippy::too_many_arguments)]
fn range_steps_indexed<'r>(
    repo: &'r Repository,
    base_oid: Option<git2::Oid>,
    tip_oid: Option<git2::Oid>,
    working_tree: bool,
    tip_graph: Option<&Graph>,
    status_index: &mut Option<Result<super::status_steps::StatusIndex<'r>, String>>,
    record: &RecordView,
    at_base: Option<&RecordView>,
    created: bool,
) -> Option<super::status_steps::Steps> {
    use super::status_steps::{step_allowed, StatusIndex, Steps};
    if at_base.is_none() && !created {
        return None;
    }
    let base = base_oid?;
    let tip = tip_oid?;
    let index = status_index.get_or_insert_with(|| {
        StatusIndex::new(repo, base, tip).map_err(|unreadable| unreadable.message())
    });
    let index = match index {
        Ok(index) => index,
        Err(message) => {
            return Some(Steps {
                problems: vec![message.clone()],
                proven: false,
            })
        }
    };
    if working_tree {
        let (mut steps, starts) = index.judge_record_with_starts(record.kind, &record.id, tip);
        let at_tip = tip_graph.and_then(|graph| graph.records.get(&record.id));
        if at_tip.is_none_or(|old| old.path != record.path) {
            steps.proven = false;
        }
        match starts {
            Ok(starts) => {
                for from in starts.into_iter().flatten() {
                    if let Err(reason) = step_allowed(record.kind, Some(&from), &record.status) {
                        steps.problems.push(format!(
                            "status {from} -> {} is refused in the working tree: {reason}",
                            record.status
                        ));
                        steps.proven = false;
                    }
                }
            }
            Err(unreadable) => {
                steps.problems.push(unreadable);
                steps.proven = false;
            }
        }
        return Some(steps);
    }
    Some(index.judge_record(record.kind, &record.id))
}

/// The evidence a reviewer sees when a range unblocks a task: the Blocker
/// the base recorded, which the range removes.
fn unblock_notice(old: &RecordView, record: &RecordView) -> Option<Finding> {
    if record.kind != RecordKind::Task || old.status != "blocked" || record.status == "blocked" {
        return None;
    }
    let blocker = super::record_text::parse_blocker(&old.body).unwrap_or_default();
    let field = |value: &str| {
        if value.is_empty() {
            "(none recorded)".to_string()
        } else {
            value.to_string()
        }
    };
    Some(Finding::new(
        format!(
            "{} is unblocked in this range ({} -> {}); the Blocker it removes: reason: {}; owner: {}; revisit: {}",
            record.id,
            old.status,
            record.status,
            field(&blocker.reason),
            field(&blocker.owner),
            field(&blocker.revisit)
        ),
        remedy::RECORD_UNBLOCKED.remedy(),
    ))
}

/// On a verified integration line, the paths of the landing that brought a
/// spec's approval or supersession into the range, when that landing is a
/// merge on the line's first-parent chain from `head` back to `base`: the
/// landed pull request's own change, judged as the planning-only change the
/// transition must travel in. `None` when the transition arrived by a plain
/// commit, or on the working tree, so the whole range is judged as before.
fn landing_paths(
    repo: &Repository,
    base: &str,
    head: Option<&str>,
    record: &RecordView,
) -> Result<Option<Vec<String>>, String> {
    let to = record.status.as_str();
    if record.kind != RecordKind::Spec || !matches!(to, "approved" | "superseded") {
        return Ok(None);
    }
    let Some(head) = head else {
        return Ok(None);
    };
    let base = resolve_commit(repo, base)?.ok_or("cannot resolve spec landing base")?;
    let tip = resolve_commit(repo, head)?.ok_or("cannot resolve spec landing head")?;
    let mut commit = repo.find_commit(tip).map_err(|error| error.to_string())?;
    let status_at = |commit: &git2::Commit<'_>| -> Result<Option<String>, String> {
        let tree = commit.tree().map_err(|error| error.to_string())?;
        let entry = match tree.get_path(Path::new(&record.path)) {
            Ok(entry) => entry,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let blob = repo
            .find_blob(entry.id())
            .map_err(|error| error.to_string())?;
        let text = std::str::from_utf8(blob.content())
            .map_err(|error| format!("spec landing record is not valid UTF-8: {error}"))?;
        RecordView::parse(record.kind, &record.path, text).map(|view| Some(view.status))
    };
    while commit.id() != base {
        if history::parents(repo, &commit)
            .map_err(|error| error.to_string())?
            .is_empty()
        {
            return Ok(None);
        }
        let parent = history::parent(repo, &commit, 0).map_err(|error| error.to_string())?;
        let arrived = status_at(&commit)?.as_deref() == Some(to)
            && status_at(&parent)?.as_deref() != Some(to);
        if arrived {
            if history::parents(repo, &commit)
                .map_err(|error| error.to_string())?
                .len()
                < 2
            {
                return Ok(None);
            }
            return changed_paths(
                repo,
                &parent.id().to_string(),
                Some(&commit.id().to_string()),
            )
            .map(Some);
        }
        commit = parent;
    }
    Ok(None)
}

/// Task IDs the request completes from its merge base with the target.
///
/// # Errors
///
/// Returns an error when the merge base, its records or reopen history cannot be read.
pub fn task_completions_in_range(
    repo: &Repository,
    base: &str,
    head: &str,
    candidates: &Graph,
) -> Result<Vec<String>, String> {
    if candidates.records.is_empty() {
        return Ok(Vec::new());
    }
    let commit = |revision: &str| {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map(|commit| commit.id())
            .map_err(|error| format!("{revision}: {}", error.message()))
    };
    let anchor = history::merge_base(repo, commit(base)?, commit(head)?)
        .map_err(|error| format!("no merge-base of {base} and {head}: {}", error.message()))?
        .to_string();
    let before = Graph::from_revision(repo, &anchor)?;
    let reopened = reopened_in_range(repo, &anchor, Some(head), candidates)?;
    Ok(candidates
        .tasks()
        .filter(|task| {
            if task.status != "complete" {
                return false;
            }
            let previous = before.records.get(&task.id);
            previous.is_none_or(|old| old.status != "complete")
                || reopened.contains(&task.id)
                || (previous.is_some_and(|old| old.content != task.content)
                    && is_recompletion(previous, task))
        })
        .map(|task| task.id.clone())
        .collect())
}

/// Complete tasks whose status left `complete` inside this range, including
/// when its endpoint block is unchanged. Historical completions without a
/// block are also walked so they cannot re-enter the migration exception.
///
/// Diffs only the `project-management/` subtree between each commit and its
/// first parent and caches parsed blob statuses by OID (TSK-1760), turning
/// `O(C * N_complete)` uncached parses into `O(C + E_pm)`.
#[allow(clippy::too_many_lines)] // Keep range diff, blob cache and boundary checks in one pass.
pub(super) fn reopened_in_range(
    repo: &Repository,
    base: &str,
    head: Option<&str>,
    after: &Graph,
) -> Result<BTreeSet<String>, String> {
    let candidate_by_path: HashMap<&str, &RecordView> = after
        .records
        .values()
        .filter(|record| record.kind == RecordKind::Task && record.status == "complete")
        .map(|record| (record.path.as_str(), record))
        .collect();
    let mut reopened = BTreeSet::new();
    if candidate_by_path.is_empty() {
        return Ok(reopened);
    }
    let resolve = |revision: &str| {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map(|commit| commit.id())
            .map_err(|error| format!("cannot read reopen history at {revision}: {error}"))
    };
    let base_oid = resolve(base)?;
    let tip_oid = resolve(head.unwrap_or("HEAD"))?;
    let mut walk = history::revwalk(repo).map_err(|error| error.to_string())?;
    walk.push(tip_oid)
        .and_then(|()| walk.hide(base_oid))
        .map_err(|error| error.to_string())?;
    let commits: Vec<git2::Oid> = walk
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    if commits.is_empty() {
        return Ok(reopened);
    }
    let in_range: std::collections::HashSet<git2::Oid> = commits.iter().copied().collect();
    let mut pm_cache: HashMap<git2::Oid, Option<git2::Oid>> = HashMap::new();
    let mut pm_of = |oid: git2::Oid| -> Result<Option<git2::Oid>, String> {
        if let Some(&cached) = pm_cache.get(&oid) {
            return Ok(cached);
        }
        let pm = pm_tree_oid(repo, oid)?;
        pm_cache.insert(oid, pm);
        Ok(pm)
    };
    let mut status_cache: HashMap<git2::Oid, String> = HashMap::new();
    let mut status_of_blob =
        |oid: git2::Oid, commit: git2::Oid, path: &str| -> Result<String, String> {
            if let Some(status) = status_cache.get(&oid) {
                return Ok(status.clone());
            }
            let blob = repo
                .find_blob(oid)
                .map_err(|error| format!("cannot read {path} at {commit}: {error}"))?;
            let text = std::str::from_utf8(blob.content())
                .map_err(|error| format!("cannot decode {path} at {commit}: {error}"))?;
            let (_, status) = RecordView::parse_id_and_status(RecordKind::Task, text)?;
            status_cache.insert(oid, status.clone());
            Ok(status)
        };
    // When `head.is_some()`, every candidate's blob at `tip_oid` already parsed
    // cleanly into `after`; pre-seed `status_cache` from `tip_oid`'s pm_tree so
    // entry-commit boundary validation skips unchanged blobs in O(1).
    let tip_pm_oid = if head.is_some() {
        pm_of(tip_oid)?
    } else {
        None
    };
    let mut checked_entry_pms: std::collections::HashSet<Option<git2::Oid>> =
        std::collections::HashSet::new();
    if head.is_some() {
        checked_entry_pms.insert(tip_pm_oid);
    }
    let mut entry_commits: Vec<git2::Oid> = Vec::new();
    for oid in commits {
        let commit = repo.find_commit(oid).map_err(|error| error.to_string())?;
        let first_parent = history::parents(repo, &commit)
            .map_err(|error| error.to_string())?
            .into_iter()
            .next();
        if first_parent.is_none_or(|parent| !in_range.contains(&parent)) {
            entry_commits.push(oid);
        }
        let Some(parent) = first_parent else {
            continue;
        };
        let commit_pm = pm_of(oid)?;
        let parent_pm = pm_of(parent)?;
        if commit_pm == parent_pm {
            continue;
        }
        let parent_tree = parent_pm
            .map(|id| repo.find_tree(id))
            .transpose()
            .map_err(|error| error.to_string())?;
        let commit_tree = commit_pm
            .map(|id| repo.find_tree(id))
            .transpose()
            .map_err(|error| error.to_string())?;
        let diff = repo
            .diff_tree_to_tree(parent_tree.as_ref(), commit_tree.as_ref(), None)
            .map_err(|error| error.to_string())?;
        for delta in diff.deltas() {
            if delta.status() == git2::Delta::Deleted {
                continue;
            }
            let new_file = delta.new_file();
            let Some(rel_bytes) = new_file.path_bytes() else {
                continue;
            };
            let Ok(rel) = std::str::from_utf8(rel_bytes) else {
                continue;
            };
            let full_path = format!("project-management/{rel}");
            let Some(record) = candidate_by_path.get(full_path.as_str()) else {
                continue;
            };
            let status = status_of_blob(new_file.id(), oid, &record.path)?;
            if status != "complete" {
                let old_blob =
                    if delta.status() != git2::Delta::Added && !delta.old_file().id().is_zero() {
                        Some(delta.old_file().id())
                    } else if let Some(parent_tree) = parent_tree.as_ref() {
                        match parent_tree.get_path(Path::new(rel)) {
                            Ok(entry) if entry.kind() == Some(git2::ObjectType::Blob) => {
                                Some(entry.id())
                            }
                            Ok(_) => None,
                            Err(error) if error.code() == git2::ErrorCode::NotFound => None,
                            Err(error) => {
                                return Err(format!(
                                    "cannot read {} at {parent}: {}",
                                    record.path,
                                    error.message()
                                ));
                            }
                        }
                    } else {
                        None
                    };
                if let Some(old_id) = old_blob {
                    let old_status = status_of_blob(old_id, parent, &record.path)?;
                    if old_status == "complete" {
                        reopened.insert(record.id.clone());
                    }
                }
            }
        }
    }
    // Preserve exact parse-error detection for any candidate blob inherited
    // unchanged into an entry commit of `base..tip` (typically at most one
    // commit, and only blobs that differ from `tip_oid` when `head.is_some()`).
    for oid in entry_commits {
        let entry_pm = pm_of(oid)?;
        if !checked_entry_pms.insert(entry_pm) {
            continue;
        }
        let Some(entry_pm_id) = entry_pm else {
            continue;
        };
        let entry_tree = repo
            .find_tree(entry_pm_id)
            .map_err(|error| error.to_string())?;
        if let Some(tip_pm_id) = tip_pm_oid {
            let tip_tree = repo
                .find_tree(tip_pm_id)
                .map_err(|error| error.to_string())?;
            let diff = repo
                .diff_tree_to_tree(Some(&tip_tree), Some(&entry_tree), None)
                .map_err(|error| error.to_string())?;
            for delta in diff.deltas() {
                if delta.status() == git2::Delta::Deleted {
                    continue;
                }
                let new_file = delta.new_file();
                let Some(rel_bytes) = new_file.path_bytes() else {
                    continue;
                };
                let Ok(rel) = std::str::from_utf8(rel_bytes) else {
                    continue;
                };
                let full_path = format!("project-management/{rel}");
                if let Some(record) = candidate_by_path.get(full_path.as_str()) {
                    let _ = status_of_blob(new_file.id(), oid, &record.path)?;
                }
            }
        } else {
            for (path, record) in &candidate_by_path {
                let Some(rel) = path.strip_prefix("project-management/") else {
                    continue;
                };
                match entry_tree.get_path(Path::new(rel)) {
                    Ok(entry) => {
                        let _ = status_of_blob(entry.id(), oid, &record.path)?;
                    }
                    Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                    Err(error) => return Err(format!("cannot read {path} at {oid}: {error}")),
                }
            }
        }
    }
    Ok(reopened)
}

/// Every path a change touches, from `base` to `head` (a revision), or to
/// the working tree with its index and untracked files when `head` is `None`.
///
/// # Errors
///
/// Returns a message when a revision or the diff cannot be read.
pub fn changed_paths(
    repo: &Repository,
    base: &str,
    head: Option<&str>,
) -> Result<Vec<String>, String> {
    let tree = |revision: &str| {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_tree())
            .map_err(|error| format!("cannot read the tree of {revision}: {}", error.message()))
    };
    let base_tree = tree(base)?;
    let diff = if let Some(head) = head {
        repo.diff_tree_to_tree(Some(&base_tree), Some(&tree(head)?), None)
    } else {
        let mut options = git2::DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .update_index(false);
        repo.diff_tree_to_workdir_with_index(Some(&base_tree), Some(&mut options))
    }
    .map_err(|error| format!("cannot diff from {base}: {}", error.message()))?;
    // OS text rule (issue 79): a path is kept as its storage key, so a path
    // that is not valid UTF-8 stays its own path (valid text is unchanged and
    // no valid path equals a key with an invalid byte), never a lossy lookalike.
    let mut paths: Vec<String> = crate::git::diff_paths(&diff)
        .iter()
        .map(GitName::storage_key)
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The change context of a status verb run in `repo_root`: the paths of the
/// uncommitted work (the verb cannot know the pull request's base; CI and
/// `validate --since` judge the whole range) and the tree at the merge-base
/// of `HEAD` and the default work target, when one resolves.
///
/// # Errors
///
/// Returns an error if changed paths, target history or contextual records cannot be read.
pub fn working_context(repo_root: &Path) -> Result<(Option<Graph>, Option<Vec<String>>), String> {
    let Some(repo) = crate::hooks::repo::open(repo_root)? else {
        return Ok((None, None));
    };
    match repo.head() {
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok((None, None)),
        Err(error) => return Err(format!("cannot read working context HEAD: {error}")),
        Ok(_) => {}
    }
    let paths = changed_paths(&repo, "HEAD", None)?;
    // The target's full ref: a short `origin/main` peels a local branch or
    // tag of that name before the remote-tracking ref.
    let base = match super::work_start::default_work_target_ref(repo_root)
        .map_err(|error| error.to_string())?
    {
        Some(target) => {
            let peel = |reference: Result<git2::Reference<'_>, git2::Error>| {
                reference
                    .and_then(|reference| reference.peel_to_commit())
                    .map(|commit| commit.id())
                    .map_err(|error| error.to_string())
            };
            let anchor = history::merge_base(
                &repo,
                peel(repo.head())?,
                peel(repo.find_reference(&target))?,
            )
            .map_err(|error| error.to_string())?;
            Some(Graph::from_revision(&repo, &anchor.to_string())?)
        }
        None => None,
    };
    Ok((base, Some(paths)))
}

/// Judge a pull request: the records changed from the merge-base of `base`
/// and `head` to `head`, so work that landed on the target after the branch
/// point is not mistaken for a change of this range. The governing baseline
/// list is read from `base` itself, not from the merge-base, so a branch
/// forked before the target adopted its list cannot re-enter migration.
///
/// # Errors
///
/// Returns a message when a revision or the merge-base cannot be resolved.
pub fn judge_pull_request(repo_root: &Path, base: &str, head: &str) -> Result<Verdict, String> {
    let verdict = judge_pull_request_under(repo_root, base, head, base)?;
    with_outcome_marker(verdict, repo_root, base, Some(head))
}

/// [`judge_pull_request_under`] for a verified integration line judged as
/// one pull request (R-60): each planning landing on the line's
/// first-parent chain is judged by its own change. The caller proves the
/// line (`check_epic_line`); an unverified range is judged whole.
///
/// # Errors
///
/// Returns a message when a revision or the merge-base cannot be resolved.
pub fn judge_line_under(
    repo_root: &Path,
    base: &str,
    head: &str,
    authority: &str,
) -> Result<Verdict, String> {
    judge_pull_request_shaped(repo_root, base, head, authority, true)
}

/// [`judge_pull_request`] with the governing baseline list read from
/// `authority` instead of `base`. The pre-push hook passes the destination
/// branch's current tip here, because its `base` is a boundary of every
/// destination tip, which can belong to another line with another list.
///
/// # Errors
///
/// Returns a message when a revision or the merge-base cannot be resolved.
pub fn judge_pull_request_under(
    repo_root: &Path,
    base: &str,
    head: &str,
    authority: &str,
) -> Result<Verdict, String> {
    judge_pull_request_shaped(repo_root, base, head, authority, false)
}

fn judge_pull_request_shaped(
    repo_root: &Path,
    base: &str,
    head: &str,
    authority: &str,
    on_line: bool,
) -> Result<Verdict, String> {
    let repo = Repository::discover(repo_root).map_err(|error| error.message().to_string())?;
    let commit = |revision: &str| {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map(|commit| commit.id())
            .map_err(|error| format!("{revision}: {}", error.message()))
    };
    let target = commit(authority)?;
    let anchor = history::merge_base(&repo, commit(base)?, commit(head)?)
        .map_err(|error| format!("no merge-base of {base} and {head}: {}", error.message()))?;
    judge_range_against(
        repo_root,
        &anchor.to_string(),
        &target.to_string(),
        Some(head),
        on_line,
        None,
    )
}

/// [`judge_pull_request_under`] for a release range: each record in
/// `brought` is judged where it was introduced on its line (SPC-013 R-120).
///
/// # Errors
///
/// Returns a message when a revision or the merge-base cannot be resolved.
pub fn judge_release_range(
    repo_root: &Path,
    base: &str,
    head: &str,
    authority: &str,
    brought: &Brought,
) -> Result<Verdict, String> {
    let repo = Repository::discover(repo_root).map_err(|error| error.message().to_string())?;
    let commit = |revision: &str| {
        repo.revparse_single(revision)
            .and_then(|object| object.peel_to_commit())
            .map(|commit| commit.id())
            .map_err(|error| format!("{revision}: {}", error.message()))
    };
    let target = commit(authority)?;
    let anchor = history::merge_base(&repo, commit(base)?, commit(head)?)
        .map_err(|error| format!("no merge-base of {base} and {head}: {}", error.message()))?;
    judge_range_against(
        repo_root,
        &anchor.to_string(),
        &target.to_string(),
        Some(head),
        false,
        Some(brought),
    )
}

/// Judge the whole checked-out tree against the migration baseline, and add
/// the stale-word warnings of R-28 and R-80.
#[must_use]
pub fn validate_lifecycle(repo_root: &Path) -> Verdict {
    let graph = match Graph::from_worktree(repo_root) {
        Ok(graph) => graph,
        Err(error) => {
            let mut verdict = Verdict::default();
            verdict.add_state_errors([error]);
            verdict.sort();
            return verdict;
        }
    };
    let baseline = Baseline::load(repo_root);
    let mut verdict = Verdict::default();
    verdict.warnings.extend(baseline.warning());
    verdict.add_state_errors(baseline.errors());
    for record in graph.records.values() {
        // A reopen after the baseline is a transition: the record is judged
        // in full from then on (R-83).
        let mode = if baseline.reopened_since(record) {
            Mode::Strict
        } else {
            baseline.mode(record)
        };
        verdict.apply(
            mode,
            &record.path,
            state_problems(
                record,
                &graph,
                baseline.is_new(record),
                mode != Mode::Strict && baseline.completed_before(record),
            ),
        );
        verdict.apply_state(
            Mode::Strict,
            &record.path,
            relationship_problems(record, &graph),
        );
    }
    verdict.warnings.extend(stale_warnings(repo_root, &graph));
    verdict.sort();
    verdict
}

fn stale_warnings(repo_root: &Path, graph: &Graph) -> Vec<Finding> {
    let mut warnings = Vec::new();
    let repo = Repository::discover(repo_root).ok();
    let prefixes = match crate::hooks::policy::Policy::load_effective(repo_root) {
        Ok((policy, _)) => policy.git.branch_prefixes,
        Err(error) => {
            return vec![Finding::new(
                format!("cannot read work policy: {error}"),
                remedy::BASELINE_REVIEW.remedy(),
            )]
        }
    };
    for record in graph.records.values() {
        match record.kind {
            RecordKind::Epic if matches!(record.status.as_str(), "draft" | "planning") => {
                let done: Vec<&str> = graph
                    .tasks()
                    .filter(|task| task.epic_id.as_deref() == Some(record.id.as_str()))
                    .filter(|task| task.status == "complete")
                    .map(|task| task.id.as_str())
                    .collect();
                if !done.is_empty() {
                    warnings.push(Finding::new(
                        format!(
                            "{}: stale status: {} epic has complete tasks ({})",
                            record.path,
                            record.status,
                            done.join(", ")
                        ),
                        remedy::EPIC_STATUS.with(&[("path", &record.path), ("id", &record.id)]),
                    ));
                }
            }
            RecordKind::Task if record.status == "in_progress" => {
                let active = repo
                    .as_ref()
                    .is_some_and(|repo| has_active_branch(repo, record, &prefixes));
                if !active {
                    warnings.push(Finding::new(
                        format!(
                            "{}: stale status: in_progress with no active branch carrying {}",
                            record.path, record.id
                        ),
                        remedy::TASK_STATUS.with(&[("id", &record.id)]),
                    ));
                }
            }
            RecordKind::Task if record.status == "complete" => {
                for spec in consumed_specs(record, graph) {
                    if graph
                        .get(&spec, RecordKind::Spec)
                        .is_some_and(|spec| spec.status == "superseded")
                    {
                        warnings.push(Finding::new(
                            format!(
                                "{}: acceptance cited superseded spec {spec}; recheck it against the successor",
                                record.path
                            ),
                            remedy::SUPERSEDED_CITATION
                                .with(&[("id", &record.id), ("spec", &spec)]),
                        ));
                    }
                }
            }
            RecordKind::Spec => {
                let state = derived_spec_state(record, graph, None);
                // An approved spec whose consumers are all done is healthy:
                // `implemented` is its derived state, never written (R-32,
                // R-51). Only states that disagree with the consumers warn.
                match (record.status.as_str(), state) {
                    ("approved", SpecState::NoDeliveringConsumer) => {
                        warnings.push(Finding::new(
                            format!("{}: no delivering consumer", record.path),
                            remedy::SPEC_NO_CONSUMER.with(&[("id", &record.id)]),
                        ));
                    }
                    ("implemented", SpecState::Implemented) => {}
                    ("implemented", _) => warnings.push(Finding::new(
                        format!(
                            "{}: written `implemented` disagrees with the derived state",
                            record.path
                        ),
                        remedy::SPEC_WRITTEN_IMPLEMENTED.with(&[("path", &record.path)]),
                    )),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    warnings
}

/// A visible branch `<prefix>/<TSK-id>-<slug>`, local or remote-tracking,
/// whose tip has not landed on the task's target (R-27).
fn has_active_branch(repo: &Repository, task: &RecordView, prefixes: &[String]) -> bool {
    let target = task
        .integration_target
        .as_deref()
        .and_then(|target| {
            super::resolve_work_target(repo.workdir().unwrap_or_else(|| repo.path()), Some(target))
                .ok()
                .flatten()
        })
        .and_then(|target| {
            ["refs/heads/", "refs/remotes/"]
                .iter()
                .find_map(|prefix| repo.find_reference(&format!("{prefix}{target}")).ok())
                .and_then(|reference| reference.peel_to_commit().ok())
                .map(|commit| commit.id())
        });
    let Ok(references) = repo.references() else {
        return false;
    };
    let marker = format!("{}-", task.id);
    let remotes = crate::git::name::remote_names(repo).unwrap_or_default();
    references.flatten().any(|reference| {
        // OS text rule (issue 79): a branch that is not valid UTF-8 still
        // counts as active work when its prefix and task id match, so the name
        // is exact bytes and the prefix and marker are tested as bytes.
        let name = crate::git::name::reference_name(&reference);
        let short = if let Some(local) = name.strip_prefix(b"refs/heads/") {
            local
        } else if let Some(remote) = name.strip_prefix(b"refs/remotes/") {
            match crate::git::tracking_branch(&remote, &remotes) {
                Some(branch) => branch,
                None => return false,
            }
        } else {
            return false;
        };
        let carries = prefixes.iter().any(|prefix| {
            short
                .strip_prefix(prefix.as_bytes())
                .is_some_and(|rest| rest.starts_with(marker.as_bytes()))
        });
        if !carries {
            return false;
        }
        let Some(tip) = reference.target() else {
            return false;
        };
        match target {
            Some(target) => {
                tip != target && !history::descendant_of(repo, target, tip).unwrap_or(false)
            }
            None => true,
        }
    })
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;

#[cfg(test)]
mod r21_tests {
    #[test]
    fn r21_landing_paths_refuse_undecodable_parent_record() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        let path = "project-management/specs/SPC-001.md";
        let base = crate::git::add_commit(&repo, &[(b"seed", b"base")]);
        let parent = crate::git::add_commit(
            &repo,
            &[(
                path.as_bytes(),
                b"---\nid: SPC-001\nstatus: draft\nintegration_target: caf\xff\n---\n",
            )],
        );
        let valid = "---\nid: SPC-001\nstatus: approved\nintegration_target: main\n---\n";
        let next = crate::git::add_commit(&repo, &[(path.as_bytes(), valid.as_bytes())]);
        let tree = repo.find_commit(next).unwrap().tree().unwrap();
        let signature = git2::Signature::now("test", "test@example.invalid").unwrap();
        let head = repo
            .commit(
                None,
                &signature,
                &signature,
                "merge approval",
                &tree,
                &[
                    &repo.find_commit(parent).unwrap(),
                    &repo.find_commit(base).unwrap(),
                ],
            )
            .unwrap();
        let record = super::RecordView::parse(super::RecordKind::Spec, path, valid).unwrap();
        let answer =
            super::landing_paths(&repo, &base.to_string(), Some(&head.to_string()), &record);
        assert!(
            answer.is_err(),
            "unreadable parent must not prove a narrowed landing: {answer:?}"
        );
    }
}
