//! Object-only path checks shared by staged changes and commit ranges.
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use git2::{Delta, Repository};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::{policy::GitPolicy, PolicyLevel, Violation};
use crate::workgraph::{
    acceptance::{read_merge, MergeReading},
    history,
};

/// The shipped secret-by-nature names. A policy can narrow a rule with an
/// exception but omitting a name does not remove its denial.
pub const DEFAULT_NAMES: &[&str] = &[
    ".env",
    ".env.*",
    "*.env",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.jks",
    "*.keystore",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    ".netrc",
    ".pgpass",
    "*.tfstate",
    "*.tfstate.*",
    "kubeconfig",
    ".kube/config",
    ".aws/credentials",
    "application_default_credentials.json",
    "credentials.json",
    ".credentials.json",
];

/// A final-component glob, or a sequence of component globs at any depth.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum BlockedName {
    Pattern(String),
    Rule(NameRule),
}

/// A named denial with root-anchored exceptions and their explanation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NameRule {
    pub pattern: String,
    pub except_under: Vec<String>,
    pub reason: String,
}

/// A root-anchored protected prefix with explained exceptions.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProtectedPath {
    pub prefix: String,
    pub allow: Vec<PathAllowance>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PathAllowance {
    pub path: String,
    pub reason: String,
}

/// Typed, normalized policy suitable for composition and matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathPolicy {
    pub level: PolicyLevel,
    pub names: Vec<NameRule>,
    pub protected: Vec<ProtectedPath>,
}

#[must_use]
pub fn default_names() -> Vec<BlockedName> {
    DEFAULT_NAMES
        .iter()
        .map(|s| BlockedName::Pattern((*s).into()))
        .collect()
}

/// Validate a path in its exact spelling, without case or Unicode folding.
///
/// # Errors
/// Refuses ambiguous, non-UTF-8, or non-portable components.
fn exact(bytes: &[u8]) -> Result<String, String> {
    let name = crate::git::GitName::from_bytes(bytes);
    let text = name.rule_text().map_err(|_| "path is not UTF-8")?;
    if text.contains('\\')
        || text
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == ".." || c.ends_with(['.', ' ']))
    {
        return Err(
            "path has an empty, dot, parent, trailing dot/space, or backslash component".into(),
        );
    }
    Ok(text.to_string())
}

fn fold(text: &str) -> String {
    text.nfc().collect::<String>().to_ascii_lowercase()
}

/// One comparison spelling, independent of the host filesystem.
///
/// # Errors
/// Refuses ambiguous, non-UTF-8, or non-portable components.
pub fn normalize(bytes: &[u8]) -> Result<String, String> {
    exact(bytes).map(|text| fold(&text))
}

fn prefix(text: &str) -> Result<String, String> {
    if text == "." || text == "/" || text.is_empty() {
        return Ok(String::new());
    }
    normalize(text.strip_suffix('/').unwrap_or(text).as_bytes())
}

fn exact_prefix(text: &str) -> Result<String, String> {
    if text == "." || text == "/" || text.is_empty() {
        return Ok(String::new());
    }
    exact(text.strip_suffix('/').unwrap_or(text).as_bytes())
}

/// Root-anchored match on component boundaries; an empty prefix waives the rule.
#[must_use]
pub fn under(path: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|s| s.starts_with('/'))
}

impl PathPolicy {
    /// Expand defaults and validate every declaration, including inactive policy.
    ///
    /// # Errors
    /// A pattern, prefix or exception is invalid or unexplained.
    pub fn from_git(git: &GitPolicy) -> Result<Self, String> {
        let mut names = Vec::new();
        for entry in &git.blocked_names {
            let mut rule = match entry {
                BlockedName::Pattern(pattern) => NameRule {
                    pattern: pattern.clone(),
                    except_under: vec![],
                    reason: String::new(),
                },
                BlockedName::Rule(rule) => {
                    if rule.reason.trim().is_empty() {
                        return Err("blocked_names exception needs a reason".into());
                    }
                    rule.clone()
                }
            };
            rule.pattern = normalize(rule.pattern.as_bytes())?;
            for component in rule.pattern.split('/') {
                glob::Pattern::new(component).map_err(|e| e.to_string())?;
            }
            rule.except_under = rule
                .except_under
                .iter()
                .map(|p| exact_prefix(p))
                .collect::<Result<_, _>>()?;
            // Repeated declarations are concurrent constraints, not last-writer wins.
            names.push(rule);
        }
        for name in DEFAULT_NAMES {
            if !names.iter().any(|r| r.pattern == *name) {
                names.push(NameRule {
                    pattern: (*name).into(),
                    except_under: vec![],
                    reason: String::new(),
                });
            }
        }
        let mut protected = git.protected_paths.clone();
        for rule in &mut protected {
            rule.prefix = prefix(&rule.prefix)?;
            for allow in &mut rule.allow {
                if allow.reason.trim().is_empty() {
                    return Err("protected_paths allowance needs a reason".into());
                }
                allow.path = exact_prefix(&allow.path)?;
            }
        }
        Ok(Self {
            level: git.path_policy,
            names,
            protected,
        })
    }

    #[cfg(test)]
    fn name_hit(&self, path: &str) -> bool {
        let folded = fold(path);
        self.names.iter().any(|rule| {
            pattern_matches(&rule.pattern, &folded)
                && !rule.except_under.iter().any(|p| under(path, p))
        })
    }

    #[cfg(test)]
    fn protected_hit(&self, path: &str) -> bool {
        let folded = fold(path);
        self.protected.iter().any(|rule| {
            under(&folded, &rule.prefix) && !rule.allow.iter().any(|a| under(path, &a.path))
        })
    }

    /// Root exceptions are whole-rule waivers, made visible by doctor.
    #[must_use]
    pub fn waivers(&self) -> Vec<String> {
        self.names
            .iter()
            .filter(|r| r.except_under.iter().any(String::is_empty))
            .map(|r| format!("blocked_names {}: {}", r.pattern, r.reason))
            .chain(self.protected.iter().flat_map(|r| {
                r.allow
                    .iter()
                    .filter(|a| a.path.is_empty())
                    .map(|a| format!("protected_paths {}: {}", r.prefix, a.reason))
            }))
            .collect()
    }
}

#[cfg(test)]
fn pattern_matches(pattern: &str, path: &str) -> bool {
    let components: Vec<_> = path.split('/').collect();
    let pattern: Vec<_> = pattern.split('/').collect();
    let matches = |parts: &[&str]| {
        pattern
            .iter()
            .zip(parts)
            .all(|(p, c)| glob::Pattern::new(p).is_ok_and(|p| p.matches(c)))
    };
    if pattern.len() == 1 {
        matches(&components[components.len() - 1..])
    } else {
        components.windows(pattern.len()).any(matches)
    }
}

/// Pre-compiled name rule for repeated path matching without recompiling globs.
struct CompiledNameRule<'a> {
    components: Vec<glob::Pattern>,
    except_under: &'a [String],
}

/// Pre-compiled view of a [`PathPolicy`] shared across commits and worker threads.
struct CompiledPathPolicy<'a> {
    policy: &'a PathPolicy,
    names: Vec<CompiledNameRule<'a>>,
}

impl<'a> CompiledPathPolicy<'a> {
    fn new(policy: &'a PathPolicy) -> Result<Self, String> {
        let mut names = Vec::with_capacity(policy.names.len());
        for rule in &policy.names {
            let mut components = Vec::new();
            for component in rule.pattern.split('/') {
                components.push(glob::Pattern::new(component).map_err(|e| e.to_string())?);
            }
            names.push(CompiledNameRule {
                components,
                except_under: &rule.except_under,
            });
        }
        Ok(Self { policy, names })
    }

    fn name_hit(&self, path: &str, folded: &str) -> bool {
        let path_components: Vec<&str> = folded.split('/').collect();
        self.names.iter().any(|rule| {
            let matched = if rule.components.len() == 1 {
                path_components
                    .last()
                    .is_some_and(|last| rule.components[0].matches(last))
            } else {
                path_components.windows(rule.components.len()).any(|parts| {
                    rule.components
                        .iter()
                        .zip(parts)
                        .all(|(pattern, component)| pattern.matches(component))
                })
            };
            matched && !rule.except_under.iter().any(|p| under(path, p))
        })
    }

    fn protected_hit(&self, path: &str, folded: &str) -> bool {
        self.policy.protected.iter().any(|rule| {
            under(folded, &rule.prefix) && !rule.allow.iter().any(|a| under(path, &a.path))
        })
    }
}

/// The gate cannot prevent repair of its own inputs. Matches the exact validated path.
#[must_use]
pub fn exempt(path: &str) -> bool {
    path.rsplit('/').next() == Some(".gitignore")
        || matches!(
            path,
            ".codeflow/policy.json"
                | ".codeflow/project.toml"
                | ".codeflow/bootstrap.sh"
                | ".codeflow/bootstrap.ps1"
                | ".codeflow/ci-setup.sh"
                | ".github/workflows/codeflow-policy.yml"
                | ".github/workflows/codeflow-ci.yml"
        )
        || path
            .strip_prefix(".codeflow/git-hooks/")
            .is_some_and(|s| !s.contains('/'))
}

#[derive(Debug, Default)]
pub struct Report {
    pub violations: Vec<Violation>,
    pub notes: Vec<String>,
}

impl Report {
    fn refuse(&mut self, policy: &PathPolicy, message: String) {
        self.violations.push(Violation::new(
            "git.path_policy",
            policy.level,
            message,
            crate::remedy::PATH_POLICY.remedy(),
        ));
    }
}

const LINK: u32 = 0o120_000;
const GITLINK: u32 = 0o160_000;

/// Cached SHA-1 OID of an empty Git blob (`e69de29...`).
fn empty_blob_oid() -> git2::Oid {
    static EMPTY_BLOB: OnceLock<git2::Oid> = OnceLock::new();
    *EMPTY_BLOB.get_or_init(|| {
        git2::Oid::hash_object(git2::ObjectType::Blob, b"").expect("empty blob oid")
    })
}

/// One entry a change introduces, as the index or a commit tree records it.
struct Entry<'a> {
    raw: &'a [u8],
    deleted: bool,
    mode: u32,
    id: git2::Oid,
}

fn check_entry(
    repo: &Repository,
    odb: &git2::Odb<'_>,
    compiled: &CompiledPathPolicy<'_>,
    content: Option<&ContentRules>,
    report: &mut Report,
    entry: &Entry<'_>,
) -> Result<(), String> {
    let shown = crate::git::GitName::from_bytes(entry.raw)
        .display()
        .to_string();
    let exact_path = exact(entry.raw);
    if compiled.policy.level.is_active() {
        check_path(repo, compiled, report, &shown, exact_path.as_deref(), entry)?;
    }
    if let Some(content) = content {
        content.check(odb, report, &shown, exact_path.as_deref(), entry)?;
    }
    Ok(())
}

fn check_content(
    odb: &git2::Odb<'_>,
    content: &ContentRules,
    report: &mut Report,
    entry: &Entry<'_>,
) -> Result<(), String> {
    let shown = crate::git::GitName::from_bytes(entry.raw)
        .display()
        .to_string();
    content.check(odb, report, &shown, exact(entry.raw).as_deref(), entry)
}

/// The files a merge commit records that no parent holds at that path with
/// that content and mode: every blob the merge itself introduced, whether
/// a hand resolution or the automatic merge produced it.
fn merge_introduced(
    repo: &Repository,
    tree: &git2::Tree<'_>,
    parents: &[git2::Oid],
) -> Result<std::collections::BTreeMap<Vec<u8>, (u32, git2::Oid)>, String> {
    let mut introduced: Option<std::collections::BTreeMap<Vec<u8>, (u32, git2::Oid)>> = None;
    for parent in parents {
        let parent = repo
            .find_commit(*parent)
            .and_then(|c| c.tree())
            .map_err(|e| e.to_string())?;
        // A merge tree identical to any parent introduces no blob of its own.
        if parent.id() == tree.id() {
            return Ok(std::collections::BTreeMap::new());
        }
        let mut options = git2::DiffOptions::new();
        options
            .include_typechange(true)
            .skip_binary_check(true)
            .disable_pathspec_match(true);
        let diff = repo
            .diff_tree_to_tree(Some(&parent), Some(tree), Some(&mut options))
            .map_err(|e| e.to_string())?;
        let mut changed = std::collections::BTreeMap::new();
        for delta in diff.deltas().filter(|d| d.status() != Delta::Deleted) {
            let file = delta.new_file();
            let raw = file.path_bytes().ok_or("diff has no path")?.to_vec();
            changed.insert(raw, (u32::from(file.mode()), file.id()));
        }
        introduced = Some(match introduced {
            None => changed,
            Some(mut kept) => {
                kept.retain(|path, _| changed.contains_key(path));
                kept
            }
        });
        if introduced
            .as_ref()
            .is_some_and(std::collections::BTreeMap::is_empty)
        {
            return Ok(std::collections::BTreeMap::new());
        }
    }
    Ok(introduced.unwrap_or_default())
}

/// Look up one raw path in `tree` by exact byte components, matching
/// `git2::Index::read_tree` (which stores only non-tree leaf entries).
fn lookup_tree_entry(
    repo: &Repository,
    tree: &git2::Tree<'_>,
    raw_path: &[u8],
) -> Result<Option<(u32, git2::Oid)>, String> {
    let mut parts = raw_path.split(|b| *b == b'/').peekable();
    let mut current_owned: Option<git2::Tree<'_>> = None;
    while let Some(part) = parts.next() {
        if part.is_empty() {
            return Ok(None);
        }
        let found = {
            let current = current_owned.as_ref().unwrap_or(tree);
            current
                .get_name_bytes(part)
                .map(|entry| (entry.kind(), entry.id(), entry.filemode()))
        };
        let Some((kind, id, filemode)) = found else {
            return Ok(None);
        };
        if parts.peek().is_some() {
            if kind != Some(git2::ObjectType::Tree) {
                return Ok(None);
            }
            current_owned = Some(repo.find_tree(id).map_err(|e| e.to_string())?);
        } else {
            if kind == Some(git2::ObjectType::Tree) {
                return Ok(None);
            }
            return Ok(Some((u32::try_from(filemode).unwrap_or(0), id)));
        }
    }
    Ok(None)
}

fn check_path(
    repo: &Repository,
    compiled: &CompiledPathPolicy<'_>,
    report: &mut Report,
    shown: &str,
    path: Result<&str, &String>,
    entry: &Entry<'_>,
) -> Result<(), String> {
    let policy = compiled.policy;
    let Entry {
        deleted, mode, id, ..
    } = *entry;
    let path = match path {
        Ok(path) => path.to_string(),
        Err(error) => {
            report.refuse(policy, format!("{shown}: {error}"));
            return Ok(());
        }
    };
    // A gate input skips the name and prefix rules so the gate can repair its
    // own inputs, but only as a regular file: a link is still judged by its
    // target below, and any other entry type refuses.
    let input = exempt(&path);
    if input && !deleted && mode != LINK && !matches!(mode, 0o100_644 | 0o100_755 | 0o100_664) {
        let kind = if mode == GITLINK {
            "a gitlink".to_string()
        } else {
            format!("an entry of mode {mode:o}")
        };
        report.refuse(
            policy,
            format!("gate input {shown} is {kind}; it must be a regular file or a safe symlink"),
        );
        return Ok(());
    }
    if !input {
        let folded = fold(&path);
        if compiled.protected_hit(&path, &folded) {
            report.refuse(policy, format!("protected path changed: {shown}"));
        }
        if compiled.name_hit(&path, &folded) {
            if deleted {
                report.notes.push(format!(
                    "deleted blocked name {shown}; its earlier content remains in history"
                ));
            } else {
                report.refuse(policy, format!("blocked name changed: {shown}"));
            }
        }
    }
    if !deleted && mode == LINK {
        let blob = repo
            .find_blob(id)
            .map_err(|e| format!("cannot read symlink {shown}: {e}"))?;
        // "./docs" and "docs/" name the same path as "docs".
        let content = blob.content();
        let content = content.strip_prefix(b"./").unwrap_or(content);
        let target = exact(content.strip_suffix(b"/").unwrap_or(content));
        // A letter then a colon is a Windows drive path, rooted ("C:/x") or
        // drive-relative ("C:x"); either can leave the tree.
        let drive =
            |t: &str| matches!(t.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        match target {
            Ok(target) if !(target.starts_with('/') || drive(&target)) => {
                let resolved = path.rsplit_once('/').map_or_else(
                    || target.clone(),
                    |(parent, _)| format!("{parent}/{target}"),
                );
                if !exempt(&resolved) {
                    let resolved_folded = fold(&resolved);
                    if compiled.name_hit(&resolved, &resolved_folded)
                        || compiled.protected_hit(&resolved, &resolved_folded)
                    {
                        report.refuse(
                            policy,
                            format!("symlink {shown} targets blocked path {resolved}"),
                        );
                    }
                }
            }
            _ => report.refuse(
                policy,
                format!("symlink {shown} has an absolute, parent, or invalid target"),
            ),
        }
    }
    Ok(())
}

fn check_diff(
    repo: &Repository,
    odb: &git2::Odb<'_>,
    compiled: &CompiledPathPolicy<'_>,
    content: Option<&ContentRules>,
    report: &mut Report,
    diff: &git2::Diff<'_>,
) -> Result<(), String> {
    for delta in diff.deltas() {
        let deleted = delta.status() == Delta::Deleted;
        let file = if deleted {
            delta.old_file()
        } else {
            delta.new_file()
        };
        let entry = Entry {
            raw: file.path_bytes().ok_or("diff has no path")?,
            deleted,
            mode: file.mode().into(),
            id: file.id(),
        };
        check_entry(repo, odb, compiled, content, report, &entry)?;
    }
    Ok(())
}

/// Judge the index Git will commit, including `GIT_INDEX_FILE`. Never follow links.
///
/// # Errors
/// Policy, HEAD, index or an introduced object cannot be read.
pub fn staged(repo: &Repository, policy: &PathPolicy) -> Result<Report, String> {
    staged_with(repo, policy, None)
}

/// [`staged`] with the size and ignored-file rules read at the authority.
///
/// # Errors
/// Policy, HEAD, index or an introduced object cannot be read.
pub fn staged_with(
    repo: &Repository,
    policy: &PathPolicy,
    content: Option<&ContentRules>,
) -> Result<Report, String> {
    let mut report = Report::default();
    if !policy.level.is_active() && content.is_none() {
        return Ok(report);
    }
    let compiled = CompiledPathPolicy::new(policy)?;
    if let Some(content) = content {
        content.preamble(&mut report);
    }
    let index = git2::Index::open(&super::conflict_markers::effective_index(repo))
        .map_err(|e| e.to_string())?;
    let tree = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|e| e.to_string())?),
        Err(e) if e.code() == git2::ErrorCode::UnbornBranch => None,
        Err(e) => return Err(e.to_string()),
    };
    let mut options = git2::DiffOptions::new();
    options
        .include_typechange(true)
        .skip_binary_check(true)
        .disable_pathspec_match(true);
    let diff = repo
        .diff_tree_to_index(tree.as_ref(), Some(&index), Some(&mut options))
        .map_err(|e| e.to_string())?;
    let odb = repo.odb().map_err(|e| e.to_string())?;
    check_diff(repo, &odb, &compiled, content, &mut report, &diff)?;
    Ok(report)
}

/// Default commit cadence for periodic progress reporting during [`range_with_options`].
pub const DEFAULT_PROGRESS_EVERY_COMMITS: usize = 50;

/// Default time cadence for periodic progress reporting during [`range_with_options`].
pub const DEFAULT_PROGRESS_EVERY_DURATION: Duration = Duration::from_secs(5);

/// Minimum commit count before [`range_with_options`] fans out across worker threads.
const PARALLEL_THRESHOLD: usize = 8;

/// Maximum worker threads used by [`range_with_options`].
const MAX_WORKERS: usize = 8;

/// Progress snapshot emitted periodically during [`range_with_options`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeProgress {
    pub processed: usize,
    pub total: usize,
    pub elapsed: Duration,
}

/// Detail of a fail-closed deadline timeout during [`range_with_options`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeTimeout {
    pub step: &'static str,
    pub processed: usize,
    pub total: usize,
    pub elapsed: Duration,
    pub limit: Duration,
}

impl std::fmt::Display for RangeTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "step {} timed out after {:.2}s (limit {:.2}s; {}/{} commits processed); \
             re-run with a higher --step-timeout-seconds or CODEFLOW_CI_STEP_TIMEOUT_SECONDS, \
             narrow the judged range with --base, or inspect large merges in the range",
            self.step,
            self.elapsed.as_secs_f64(),
            self.limit.as_secs_f64(),
            self.processed,
            self.total
        )
    }
}

/// Failure from [`range_with_options`]: an unreadable policy/object/merge or a
/// fail-closed deadline timeout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RangeError {
    Failed(String),
    TimedOut(RangeTimeout),
}

impl std::fmt::Display for RangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(message) => f.write_str(message),
            Self::TimedOut(timeout) => write!(f, "{timeout}"),
        }
    }
}

/// Options controlling progress reporting and fail-closed timeout for [`range_with_options`].
pub struct RangeOptions<'a> {
    /// Fail-closed wall-clock limit for the range scan; `None` runs unbounded.
    pub timeout: Option<Duration>,
    /// Minimum commits processed between periodic progress callbacks (0 disables commit cadence).
    pub progress_every_commits: usize,
    /// Minimum elapsed time between periodic progress callbacks.
    pub progress_every_duration: Duration,
    /// Optional progress callback invoked periodically while scanning commits.
    /// It must not wait for another worker of the same scan: a worker that
    /// also has a line to show waits for it.
    pub on_progress: Option<&'a (dyn Fn(RangeProgress) + Sync)>,
}

impl Default for RangeOptions<'_> {
    fn default() -> Self {
        Self {
            timeout: None,
            progress_every_commits: DEFAULT_PROGRESS_EVERY_COMMITS,
            progress_every_duration: DEFAULT_PROGRESS_EVERY_DURATION,
            on_progress: None,
        }
    }
}

struct ProgressTracker<'a> {
    total: usize,
    started: Instant,
    every_commits: usize,
    every_duration: Duration,
    on_progress: Option<&'a (dyn Fn(RangeProgress) + Sync)>,
    state: Mutex<(usize, Instant)>,
    /// The output lock, holding the last count shown.
    shown: Mutex<usize>,
}

impl<'a> ProgressTracker<'a> {
    fn new(total: usize, started: Instant, options: &RangeOptions<'a>) -> Self {
        Self {
            total,
            started,
            every_commits: options.progress_every_commits,
            every_duration: options.progress_every_duration,
            on_progress: options.on_progress,
            state: Mutex::new((0, started)),
            shown: Mutex::new(0),
        }
    }

    fn record(&self, processed: usize) {
        let Some(callback) = self.on_progress else {
            return;
        };
        if processed == 0 || processed >= self.total {
            return;
        }
        // Workers count with one atomic step and record with another, so a
        // worker may record 51 before another records 50: the line shows the
        // count of the worker that decided first, a true count. The count lock
        // only decides and is free again before the callback; the output lock
        // keeps the last count shown and drops a lower one, so a reader never
        // sees the count go backwards, and a slow callback stops only a worker
        // that also has a line to show.
        let now = Instant::now();
        {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (last_count, last_time) = *guard;
            if processed <= last_count {
                return;
            }
            let hit_commits =
                self.every_commits > 0 && processed - last_count >= self.every_commits;
            let hit_duration = !self.every_duration.is_zero()
                && now.duration_since(last_time) >= self.every_duration;
            if !(hit_commits || hit_duration) {
                return;
            }
            *guard = (processed, now);
        }
        let mut shown = self
            .shown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if processed <= *shown {
            return;
        }
        *shown = processed;
        callback(RangeProgress {
            processed,
            total: self.total,
            elapsed: now.duration_since(self.started),
        });
    }
}

/// Judge a single commit's introduced paths and content rules.
fn judge_commit(
    repo: &Repository,
    odb: &git2::Odb<'_>,
    compiled: &CompiledPathPolicy<'_>,
    content: Option<&ContentRules>,
    commit_id: git2::Oid,
) -> Result<Report, String> {
    let mut report = Report::default();
    let commit = repo.find_commit(commit_id).map_err(|e| e.to_string())?;
    let tree = commit.tree().map_err(|e| e.to_string())?;
    let parents = history::parents(repo, &commit).map_err(|e| e.to_string())?;
    if parents.len() > 1 {
        let reading = read_merge(repo, &commit);
        if let MergeReading::Unknown(error) = &reading {
            return Err(error.clone());
        }
        // Content is judged on every file the merge records that no
        // parent holds, which a clean automatic merge can produce too,
        // and on every path a hand resolution chose, even where it took
        // one parent's blob.
        let mut judged = if content.is_some() {
            merge_introduced(repo, &tree, &parents)?
        } else {
            std::collections::BTreeMap::new()
        };
        if let MergeReading::Changed(paths) = reading {
            for path in paths {
                let found = lookup_tree_entry(repo, &tree, &path)?;
                let entry = Entry {
                    raw: &path,
                    deleted: found.is_none(),
                    mode: found.map_or(0, |(mode, _)| mode),
                    id: found.map_or(git2::Oid::ZERO_SHA1, |(_, id)| id),
                };
                if compiled.policy.level.is_active() {
                    check_entry(repo, odb, compiled, None, &mut report, &entry)?;
                }
                if let Some((mode, id)) = found {
                    judged.insert(path, (mode, id));
                }
            }
        }
        if let Some(content) = content {
            for (raw, (mode, id)) in &judged {
                let entry = Entry {
                    raw,
                    deleted: false,
                    mode: *mode,
                    id: *id,
                };
                check_content(odb, content, &mut report, &entry)?;
            }
        }
    } else {
        let parent = parents
            .first()
            .map(|id| repo.find_commit(*id).and_then(|c| c.tree()))
            .transpose()
            .map_err(|e| e.to_string())?;
        let mut options = git2::DiffOptions::new();
        options
            .include_typechange(true)
            .skip_binary_check(true)
            .disable_pathspec_match(true);
        let diff = repo
            .diff_tree_to_tree(parent.as_ref(), Some(&tree), Some(&mut options))
            .map_err(|e| e.to_string())?;
        check_diff(repo, odb, compiled, content, &mut report, &diff)?;
    }
    Ok(report)
}

/// Judge each introduced commit, including changes later deleted. Merge paths
/// come from the shared remerge reader, never a first-parent approximation.
///
/// # Errors
/// Unreadable history, objects, or merges (including octopus merges) refuse.
pub fn range(
    root: &Path,
    base: Option<&str>,
    head: &str,
    policy: &PathPolicy,
) -> Result<Report, String> {
    range_with(root, base, head, policy, None)
}

/// [`range`] with the size and ignored-file rules read at the authority.
///
/// # Errors
/// Unreadable history, objects, or merges (including octopus merges) refuse.
pub fn range_with(
    root: &Path,
    base: Option<&str>,
    head: &str,
    policy: &PathPolicy,
    content: Option<&ContentRules>,
) -> Result<Report, String> {
    range_with_options(root, base, head, policy, content, &RangeOptions::default())
        .map_err(|error| error.to_string())
}

/// [`range_with`] with configurable progress reporting and a fail-closed
/// wall-clock deadline.
///
/// # Errors
/// Returns [`RangeError::TimedOut`] when the deadline expires before every
/// commit is judged, or [`RangeError::Failed`] on unreadable history, objects,
/// or merges.
pub fn range_with_options(
    root: &Path,
    base: Option<&str>,
    head: &str,
    policy: &PathPolicy,
    content: Option<&ContentRules>,
    options: &RangeOptions<'_>,
) -> Result<Report, RangeError> {
    let started = Instant::now();
    let deadline = options
        .timeout
        .map(|limit| (limit, started.checked_add(limit).unwrap_or(started)));
    let mut report = Report::default();
    if !policy.level.is_active() && content.is_none() {
        return Ok(report);
    }
    let compiled = CompiledPathPolicy::new(policy).map_err(RangeError::Failed)?;
    if let Some(content) = content {
        content.preamble(&mut report);
    }
    let _judgment = history::judgment();
    let repo = Repository::discover(root).map_err(|e| RangeError::Failed(e.to_string()))?;
    let oid = |rev: &str| {
        repo.revparse_single(rev)
            .and_then(|o| o.peel_to_commit())
            .map(|c| c.id())
            .map_err(|e| RangeError::Failed(e.to_string()))
    };
    let mut walk = history::revwalk(&repo).map_err(|e| RangeError::Failed(e.to_string()))?;
    walk.push(oid(head)?)
        .map_err(|e| RangeError::Failed(e.to_string()))?;
    if let Some(base) = base {
        walk.hide(oid(base)?)
            .map_err(|e| RangeError::Failed(e.to_string()))?;
    }
    let mut commits = Vec::new();
    for id in walk {
        if let Some((limit, cutoff)) = deadline {
            if Instant::now() >= cutoff {
                return Err(RangeError::TimedOut(RangeTimeout {
                    step: "path-policy",
                    processed: 0,
                    total: commits.len(),
                    elapsed: started.elapsed(),
                    limit,
                }));
            }
        }
        commits.push(id.map_err(|e| RangeError::Failed(e.to_string()))?);
    }
    let total = commits.len();
    if total == 0 {
        return Ok(report);
    }
    let tracker = ProgressTracker::new(total, started, options);
    let workers = if total >= PARALLEL_THRESHOLD {
        std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1)
            .clamp(1, MAX_WORKERS)
            .min(total)
    } else {
        1
    };

    if workers == 1 {
        let odb = repo.odb().map_err(|e| RangeError::Failed(e.to_string()))?;
        for (idx, commit_id) in commits.iter().copied().enumerate() {
            if let Some((limit, cutoff)) = deadline {
                if Instant::now() >= cutoff {
                    return Err(RangeError::TimedOut(RangeTimeout {
                        step: "path-policy",
                        processed: idx,
                        total,
                        elapsed: started.elapsed(),
                        limit,
                    }));
                }
            }
            let one = judge_commit(&repo, &odb, &compiled, content, commit_id)
                .map_err(RangeError::Failed)?;
            report.violations.extend(one.violations);
            report.notes.extend(one.notes);
            tracker.record(idx + 1);
        }
        return Ok(report);
    }

    scan_commits_parallel(
        repo.path(),
        &commits,
        workers,
        &compiled,
        content,
        &tracker,
        started,
        deadline,
        &mut report,
    )?;
    Ok(report)
}

struct ParallelState<'a> {
    git_dir: &'a Path,
    commits: &'a [git2::Oid],
    compiled: &'a CompiledPathPolicy<'a>,
    content: Option<&'a ContentRules>,
    tracker: &'a ProgressTracker<'a>,
    deadline: Option<(Duration, Instant)>,
    next_index: AtomicUsize,
    completed: AtomicUsize,
    cancelled: AtomicBool,
    timed_out: AtomicBool,
    first_error: Mutex<Option<(usize, String)>>,
    collected: Mutex<Vec<(usize, Report)>>,
}

impl ParallelState<'_> {
    fn record_error(&self, idx: usize, error: String) {
        self.cancelled.store(true, Ordering::Relaxed);
        let mut guard = self
            .first_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_mut() {
            Some((best_idx, _)) if *best_idx <= idx => {}
            _ => *guard = Some((idx, error)),
        }
    }

    fn run_worker(&self) {
        let _worker_judgment = history::judgment();
        let worker_repo = match Repository::open(self.git_dir) {
            Ok(repo) => repo,
            Err(error) => return self.record_error(0, error.to_string()),
        };
        let worker_odb = match worker_repo.odb() {
            Ok(odb) => odb,
            Err(error) => return self.record_error(0, error.to_string()),
        };
        let mut local_reports: Vec<(usize, Report)> = Vec::new();
        while !self.cancelled.load(Ordering::Relaxed) {
            if let Some((_, cutoff)) = self.deadline {
                if Instant::now() >= cutoff {
                    self.timed_out.store(true, Ordering::Relaxed);
                    self.cancelled.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let idx = self.next_index.fetch_add(1, Ordering::Relaxed);
            if idx >= self.commits.len() {
                break;
            }
            match judge_commit(
                &worker_repo,
                &worker_odb,
                self.compiled,
                self.content,
                self.commits[idx],
            ) {
                Ok(one) => {
                    if !one.violations.is_empty() || !one.notes.is_empty() {
                        local_reports.push((idx, one));
                    }
                    let done = self.completed.fetch_add(1, Ordering::Relaxed) + 1;
                    self.tracker.record(done);
                }
                Err(error) => {
                    self.record_error(idx, error);
                    break;
                }
            }
        }
        if !local_reports.is_empty() {
            let mut guard = self
                .collected
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.extend(local_reports);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_commits_parallel(
    git_dir: &Path,
    commits: &[git2::Oid],
    workers: usize,
    compiled: &CompiledPathPolicy<'_>,
    content: Option<&ContentRules>,
    tracker: &ProgressTracker<'_>,
    started: Instant,
    deadline: Option<(Duration, Instant)>,
    report: &mut Report,
) -> Result<(), RangeError> {
    let state = ParallelState {
        git_dir,
        commits,
        compiled,
        content,
        tracker,
        deadline,
        next_index: AtomicUsize::new(0),
        completed: AtomicUsize::new(0),
        cancelled: AtomicBool::new(false),
        timed_out: AtomicBool::new(false),
        first_error: Mutex::new(None),
        collected: Mutex::new(Vec::new()),
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| state.run_worker());
        }
    });
    if state.timed_out.load(Ordering::Relaxed) {
        if let Some((limit, _)) = deadline {
            return Err(RangeError::TimedOut(RangeTimeout {
                step: "path-policy",
                processed: state.completed.load(Ordering::Relaxed),
                total: commits.len(),
                elapsed: started.elapsed(),
                limit,
            }));
        }
    }
    if let Some((_, error)) = state
        .first_error
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        return Err(RangeError::Failed(error));
    }
    let mut parts = state
        .collected
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    parts.sort_by_key(|(idx, _)| *idx);
    for (_, one) in parts {
        report.violations.extend(one.violations);
        report.notes.extend(one.notes);
    }
    Ok(())
}

/// A new or changed file larger than this is reported: 1 MiB.
pub const WARN_BYTES: u64 = 1 << 20;

/// The size limit when the authority's policy names none: 10 MiB.
pub const DEFAULT_LIMIT_BYTES: u64 = 10 << 20;

/// The project settings key a fresh `codeflow init` writes, so the default
/// size limit refuses in a new scaffold; `update` never writes it.
pub const SIZE_RULE_KEY: &str = "file_size_rule";

/// The project settings file, read at the authority for [`SIZE_RULE_KEY`].
const PROJECT_FILE: &str = ".codeflow/project.toml";

/// `git.ignored_files`: new or changed files the authority's `.gitignore`
/// files exclude. Absent, the level is `warn` and nothing is allowed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IgnoredFiles {
    #[serde(default = "warn_level")]
    pub level: PolicyLevel,
    #[serde(default)]
    pub allow: Vec<PathAllowance>,
}

fn warn_level() -> PolicyLevel {
    PolicyLevel::Warn
}

impl Default for IgnoredFiles {
    fn default() -> Self {
        Self {
            level: PolicyLevel::Warn,
            allow: Vec::new(),
        }
    }
}

impl IgnoredFiles {
    /// The allowed prefixes in the comparison spelling.
    ///
    /// # Errors
    /// An entry has no reason or an invalid path.
    pub fn allowed(&self) -> Result<Vec<String>, String> {
        self.allow
            .iter()
            .map(|a| {
                if a.reason.trim().is_empty() {
                    Err("ignored_files allowance needs a reason".to_string())
                } else {
                    prefix(&a.path)
                }
            })
            .collect()
    }
}

/// `git.max_file_bytes`: an explicit size limit. Either field opts the
/// project in to refusal and replaces that part of the default.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MaxFileBytes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub except_under: Option<Vec<String>>,
}

impl MaxFileBytes {
    /// The limit and the exempt prefixes in the comparison spelling.
    ///
    /// # Errors
    /// The limit is zero or a prefix is invalid.
    pub fn resolved(&self) -> Result<(u64, Vec<String>), String> {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT_BYTES);
        if limit == 0 {
            return Err("max_file_bytes limit must be at least 1".into());
        }
        let except = self
            .except_under
            .iter()
            .flatten()
            .map(|p| prefix(p))
            .collect::<Result<_, _>>()?;
        Ok((limit, except))
    }
}

/// The `.gitignore` files of one authority tree, by the directory that
/// holds each, in the comparison spelling ("" for the root).
#[derive(Default)]
struct IgnoreRules {
    dirs: std::collections::BTreeMap<String, Vec<ignore::gitignore::Gitignore>>,
}

impl IgnoreRules {
    fn read(repo: &Repository, commit: git2::Oid) -> Result<Self, String> {
        let mut rules = Self::default();
        let tree = repo
            .find_commit(commit)
            .and_then(|c| c.tree())
            .map_err(|e| format!("cannot read the authority tree {commit}: {e}"))?;
        let mut failure = None;
        crate::git::walk_tree(repo, &tree, &mut |name, entry| {
            let regular = matches!(entry.filemode(), 0o100_644 | 0o100_755 | 0o100_664);
            if regular && entry.name_bytes().eq_ignore_ascii_case(b".gitignore") {
                if let Err(error) = rules.add(repo, name, entry.id()) {
                    failure = Some(error);
                    return crate::git::Walk::Stop;
                }
            }
            crate::git::Walk::Continue
        })
        .map_err(|e| format!("cannot read the authority tree {commit}: {e}"))?;
        failure.map_or(Ok(rules), Err)
    }

    fn add(
        &mut self,
        repo: &Repository,
        name: &crate::git::GitName,
        id: git2::Oid,
    ) -> Result<(), String> {
        let shown = name.display().to_string();
        let path = normalize(name.bytes()).map_err(|e| format!("{shown}: {e}"))?;
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_string();
        let blob = repo
            .find_blob(id)
            .map_err(|e| format!("cannot read {shown}: {e}"))?;
        let text =
            std::str::from_utf8(blob.content()).map_err(|_| format!("{shown} is not UTF-8"))?;
        // Git skips a byte order mark at the start of the file.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // Matched case-insensitively, so a case variant of an excluded name
        // is excluded too. Paths are passed relative to `dir`.
        let mut builder = ignore::gitignore::GitignoreBuilder::new("");
        builder
            .case_insensitive(true)
            .map_err(|e| format!("{shown}: {e}"))?;
        // Lines end at a line feed; a carriage return before it is dropped.
        // Each line is composed (NFC) to match the paths it is compared with.
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            builder
                .add_line(
                    Some(std::path::PathBuf::from(&shown)),
                    &line.nfc().collect::<String>(),
                )
                .map_err(|e| format!("{shown}: {e}"))?;
        }
        let matcher = builder.build().map_err(|e| format!("{shown}: {e}"))?;
        self.dirs.entry(dir).or_default().push(matcher);
        Ok(())
    }

    /// The nearest `.gitignore` with a line matching `components`, as git
    /// reads them: `Some(Ok(rule))` excludes, `Some(Err(()))` re-includes.
    /// Where two files at one level disagree (case variants of the name),
    /// exclusion wins.
    fn decide(&self, components: &[&str], is_dir: bool) -> Option<Result<String, ()>> {
        for depth in (0..components.len()).rev() {
            let Some(matchers) = self.dirs.get(&components[..depth].join("/")) else {
                continue;
            };
            let relative = components[depth..].join("/");
            let mut kept = false;
            for matcher in matchers {
                match matcher.matched(&relative, is_dir) {
                    ignore::Match::Ignore(glob) => {
                        let from = glob
                            .from()
                            .map_or_else(String::new, |f| format!(" in {}", f.display()));
                        return Some(Ok(format!("`{}`{from}", glob.original())));
                    }
                    ignore::Match::Whitelist(_) => kept = true,
                    ignore::Match::None => {}
                }
            }
            if kept {
                return Some(Err(()));
            }
        }
        None
    }

    /// The rule that excludes `path`, if any. A file beneath an excluded
    /// directory is excluded whatever a deeper `.gitignore` says, since git
    /// never reads one there.
    fn excludes(&self, path: &str) -> Option<String> {
        let components: Vec<&str> = path.split('/').collect();
        for end in 1..components.len() {
            if let Some(Ok(rule)) = self.decide(&components[..end], true) {
                return Some(rule);
            }
        }
        self.decide(&components, false).and_then(Result::ok)
    }
}

/// The size and ignored-file rules as the policy authority holds them: its
/// policy keys, its project kind and the `.gitignore` files of its trees.
/// Nothing is read from the working tree or the change being judged.
pub struct ContentRules {
    ignored_level: PolicyLevel,
    ignored_allow: Vec<String>,
    /// One rule set per authority tree; any tree's exclusion counts.
    ignore: Vec<Result<IgnoreRules, String>>,
    limit: u64,
    except_under: Vec<String>,
    refuse: bool,
}

impl ContentRules {
    /// Read the rules at the authority `commit`, whose policy is `git`.
    /// With no commit (an unborn repository), `project` is the project
    /// settings the authority holds and no ignore rule applies.
    ///
    /// # Errors
    /// A declaration is invalid, or the authority commit or its project
    /// settings cannot be read. An unreadable `.gitignore` is reported at
    /// the `git.ignored_files` level instead.
    pub fn at(
        repo: &Repository,
        git: &GitPolicy,
        commit: Option<git2::Oid>,
        project: Option<&toml::Value>,
    ) -> Result<Self, String> {
        let ignored = git.ignored_files.clone().unwrap_or_default();
        let (limit, except_under) = git.max_file_bytes.clone().unwrap_or_default().resolved()?;
        let refuse = git.max_file_bytes.is_some()
            || match commit {
                Some(commit) => new_scaffold(project_at(repo, commit)?.as_ref()),
                None => new_scaffold(project),
            };
        let ignore = match commit {
            Some(commit) if ignored.level.is_active() => vec![IgnoreRules::read(repo, commit)],
            _ => Vec::new(),
        };
        Ok(Self {
            ignored_level: ignored.level,
            ignored_allow: ignored.allowed()?,
            ignore,
            limit,
            except_under,
            refuse,
        })
    }

    /// The rules at the authority commit `rev`, with the policy that commit
    /// holds and the shipped defaults where it holds none, as `codeflow ci`
    /// reads them. Nothing is read from the working copy.
    ///
    /// # Errors
    /// The repository, `rev` or its policy cannot be read, the policy fails
    /// the schema, or as [`ContentRules::at`].
    pub fn at_authority(root: &Path, rev: &str) -> Result<Self, String> {
        let repo = Repository::discover(root).map_err(|e| e.to_string())?;
        let commit = Self::commit(&repo, rev)?;
        let git = super::landed_policy::checked_policy_at(&repo, commit)?.git;
        Self::at(&repo, &git, Some(commit), None)
    }

    fn commit(repo: &Repository, rev: &str) -> Result<git2::Oid, String> {
        repo.revparse_single(rev)
            .and_then(|o| o.peel_to_commit())
            .map(|c| c.id())
            .map_err(|e| {
                format!(
                    "cannot read the authority commit {}: {e}",
                    crate::git::display_text(rev)
                )
            })
    }

    /// Whether a file over the limit is refused, rather than reported.
    #[must_use]
    pub fn refuses(&self) -> bool {
        self.refuse
    }

    fn preamble(&self, report: &mut Report) {
        if !self.ignored_level.is_active() {
            return;
        }
        for error in self.ignore.iter().filter_map(|rules| rules.as_ref().err()) {
            report.violations.push(Violation::new(
                "git.ignored_files",
                self.ignored_level,
                format!("cannot read the authority's ignore rules: {error}"),
                crate::remedy::PATH_POLICY.remedy(),
            ));
        }
    }

    fn ignored(&self, report: &mut Report, shown: &str, path: Result<&str, &String>) {
        if !self.ignored_level.is_active() {
            return;
        }
        let finding = match path {
            Err(error) => Some(format!(
                "{shown}: {error}; the ignore rules cannot judge it"
            )),
            Ok(path) if !self.ignored_allow.iter().any(|a| under(path, a)) => self
                .ignore
                .iter()
                // An unreadable rule set is reported once, by the preamble.
                .filter_map(|rules| rules.as_ref().ok())
                .find_map(|rules| rules.excludes(path))
                .map(|rule| format!("ignored file changed: {shown} matches {rule}")),
            Ok(_) => None,
        };
        if let Some(message) = finding {
            report.violations.push(Violation::new(
                "git.ignored_files",
                self.ignored_level,
                message,
                crate::remedy::PATH_POLICY.remedy(),
            ));
        }
    }

    fn check(
        &self,
        odb: &git2::Odb<'_>,
        report: &mut Report,
        shown: &str,
        exact_path: Result<&str, &String>,
        entry: &Entry<'_>,
    ) -> Result<(), String> {
        // Gate inputs are never judged, so these rules cannot lock them. A
        // path that does not normalize is sized with no exception.
        if entry.deleted || entry.mode == GITLINK || exact_path.is_ok_and(exempt) {
            return Ok(());
        }
        let folded = exact_path.map(fold);
        let folded_path = match &folded {
            Ok(p) => Ok(p.as_str()),
            Err(e) => Err(*e),
        };
        self.ignored(report, shown, folded_path);
        // `except_under` names directories: a file beneath one is exempt,
        // and a prefix that is the file's own path exempts nothing.
        let beneath = |p: &str, e: &str| {
            e.is_empty() || p.strip_prefix(e).is_some_and(|s| s.starts_with('/'))
        };
        if folded_path.is_ok_and(|p| self.except_under.iter().any(|e| beneath(p, e))) {
            return Ok(());
        }
        // The blob git records: for a Git LFS path, the pointer. An empty
        // blob need not be stored (`git add -N` names it), so it sizes as 0.
        let empty = empty_blob_oid();
        let size = if entry.id == empty {
            0
        } else {
            let (size, _) = odb
                .read_header(entry.id)
                .map_err(|e| format!("cannot size {shown}: {e}"))?;
            u64::try_from(size).unwrap_or(u64::MAX)
        };
        let (level, text, routes) = if size > self.limit {
            let text = format!(
                "file too large: {shown} is {}, over the limit of {}",
                bytes(size),
                bytes(self.limit)
            );
            (PolicyLevel::Block, text, format!("; {ROUTES}"))
        } else if size > WARN_BYTES {
            let text = format!(
                "large file: {shown} is {}, over {}; keep large binaries in Git LFS or a release asset",
                bytes(size),
                bytes(WARN_BYTES)
            );
            (PolicyLevel::Warn, text, String::new())
        } else {
            return Ok(());
        };
        if self.refuse {
            report.violations.push(Violation::new(
                "git.max_file_bytes",
                level,
                format!("{text}{routes}"),
                crate::remedy::PATH_POLICY.remedy(),
            ));
        } else {
            report.notes.push(format!("{text}; {REPORTED}"));
        }
        Ok(())
    }
}

/// The admission routes a size refusal names (TSK-323, decision 8).
pub const ROUTES: &str = "admit it by tracking the path with Git LFS (the gate sizes the pointer git records), by a `limit` or `except_under` change to git.max_file_bytes in .codeflow/policy.json on the default branch through a reviewed pull request, or, from 4.2.0, by a per-path admitted row in the exemption register";

/// Why a size finding is only a report line in an updated project.
const REPORTED: &str = "reported only, since git.max_file_bytes is not set on the default branch; set it there to refuse such files";

fn bytes(size: u64) -> String {
    let tenths = size.saturating_mul(10) / (1 << 20);
    format!("{size} bytes ({}.{} MiB)", tenths / 10, tenths % 10)
}

/// Whether project settings mark a new scaffold: the size key holds any
/// value but `report`, so an unexpected value refuses.
fn new_scaffold(project: Option<&toml::Value>) -> bool {
    project
        .and_then(|p| p.get(SIZE_RULE_KEY))
        .is_some_and(|v| v.as_str() != Some("report"))
}

fn project_at(repo: &Repository, commit: git2::Oid) -> Result<Option<toml::Value>, String> {
    let tree = repo
        .find_commit(commit)
        .and_then(|c| c.tree())
        .map_err(|e| format!("cannot read the authority tree {commit}: {e}"))?;
    let entry = match tree.get_path(Path::new(PROJECT_FILE)) {
        Ok(entry) => entry,
        Err(e) if e.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let blob = repo.find_blob(entry.id()).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(blob.content())
        .map_err(|_| format!("project settings at {commit} are not UTF-8"))?;
    toml::from_str(text)
        .map(Some)
        .map_err(|e| format!("invalid project settings at {commit}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::super::landed_policy::{compose_paths, PathPolicySource};
    use super::*;
    use serde_json::json;

    /// Two workers that record out of order (51 before 50, or a second line
    /// decided while the first is still being written) must never show a
    /// count lower than one already shown, and a slow callback must not stop
    /// a worker that has no line to show. The first callback tells the test
    /// it has started, so the order is fixed without a sleep. Its waits are
    /// bounded only so a fault fails the test instead of hanging it.
    #[test]
    fn progress_lines_never_go_backwards_when_workers_race() {
        use std::sync::mpsc;
        let wait = Duration::from_secs(60);
        let seen: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        let (entered, first_entered) = mpsc::channel::<()>();
        let (quiet_done, wait_quiet) = mpsc::channel::<()>();
        let entered = Mutex::new(entered);
        let wait_quiet = Mutex::new(wait_quiet);
        let quiet_returned = std::sync::atomic::AtomicBool::new(false);
        let callback = |progress: RangeProgress| {
            if progress.processed == 50 {
                entered.lock().unwrap().send(()).unwrap();
                // A worker with no line to show returns while this one writes.
                let returned = wait_quiet.lock().unwrap().recv_timeout(wait).is_ok();
                quiet_returned.store(returned, Ordering::SeqCst);
            }
            seen.lock().unwrap().push(progress.processed);
        };
        let options = RangeOptions {
            timeout: None,
            progress_every_commits: 50,
            progress_every_duration: Duration::from_secs(3600),
            on_progress: Some(&callback),
        };
        let tracker = ProgressTracker::new(200, Instant::now(), &options);
        std::thread::scope(|scope| {
            scope.spawn(|| tracker.record(50));
            first_entered.recv_timeout(wait).unwrap();
            // Decided while 50 is still being written: shown after it.
            let second = scope.spawn(|| tracker.record(100));
            scope.spawn(|| {
                tracker.record(60);
                quiet_done.send(()).unwrap();
            });
            second.join().unwrap();
        });
        assert!(
            quiet_returned.load(Ordering::SeqCst),
            "a quiet worker waited for the callback"
        );
        assert_eq!(seen.into_inner().unwrap(), vec![50, 100]);

        // A worker that records 51 first wins the line; the later 50 adds none.
        let seen: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        let callback = |progress: RangeProgress| seen.lock().unwrap().push(progress.processed);
        let options = RangeOptions {
            on_progress: Some(&callback),
            progress_every_duration: Duration::from_secs(3600),
            ..RangeOptions::default()
        };
        let tracker = ProgressTracker::new(60, Instant::now(), &options);
        tracker.record(51);
        tracker.record(50);
        tracker.record(59);
        tracker.record(60);
        assert_eq!(seen.into_inner().unwrap(), vec![51]);
    }

    fn policy(value: serde_json::Value) -> PathPolicy {
        PathPolicy::from_git(&serde_json::from_value(value).unwrap()).unwrap()
    }

    #[test]
    fn component_patterns_prefixes_and_unicode_share_one_comparison() {
        let p = policy(
            json!({"blocked_names": ["*.PEM", ".AWS/CREDENTIALS", "café.key",
            {"pattern":"*.fixture", "except_under":["Tests/Public/"], "reason":"public data"}],
            "protected_paths": [{"prefix":"Deploy/Private", "allow":[{"path":"deploy/private/examples", "reason":"public"}]}]}),
        );
        for (path, name, protected) in [
            ("foo/bar/CERT.PEM", true, false),
            ("foo/.aws/credentials", true, false),
            ("foo/.aws/credentials/child", true, false),
            ("foo/.aws/credentials-extra", false, false),
            ("CAfe\u{301}.KEY", true, false),
            ("Tests/Public/ok.fixture", false, false),
            ("tests/public/ok.fixture", true, false),
            ("other/Tests/Public/no.fixture", true, false),
            ("Tests/Publicity/no.fixture", true, false),
            ("Deploy/Private/x", false, true),
            ("deploy/private/examples/x", false, false),
            ("Deploy/Private/Examples/x", false, true),
            ("deep/deploy/private/x", false, false),
            ("deploy/privately/x", false, false),
        ] {
            let path = exact(path.as_bytes()).unwrap();
            assert_eq!(p.name_hit(&path), name, "{path}");
            assert_eq!(p.protected_hit(&path), protected, "{path}");
        }
        let p = policy(json!({"blocked_names":["cafe\u{301}.fixture"]}));
        assert!(p.name_hit("café.fixture"));
        // The fold deliberately does not fold non-ASCII case.
        assert!(!p.name_hit("CAFÉ.fixture"));
    }

    #[test]
    fn ambiguous_components_refuse_without_lossy_conversion() {
        for path in [
            b"".as_slice(),
            b"a//b",
            b"./b",
            b"a/../b",
            b"a./b",
            b"a /b",
            b"a\\b",
            b"a/\xff",
            b"/a",
            b"a/",
        ] {
            assert!(normalize(path).is_err(), "{path:?}");
        }
    }

    #[test]
    fn exemptions_require_exact_spelling_and_root_anchoring() {
        for path in [
            ".codeflow/policy.json",
            ".codeflow/project.toml",
            ".codeflow/bootstrap.sh",
            ".codeflow/bootstrap.ps1",
            ".codeflow/ci-setup.sh",
            ".codeflow/git-hooks/pre-commit",
            ".github/workflows/codeflow-policy.yml",
            ".github/workflows/codeflow-ci.yml",
            ".gitignore",
            "deep/.gitignore",
        ] {
            let exact_path = exact(path.as_bytes()).unwrap();
            assert!(exempt(&exact_path), "{path}");
            let upper = exact(path.to_uppercase().as_bytes()).unwrap();
            assert!(!exempt(&upper), "case variant must not be exempt: {upper}");
        }
        // Positive controls: non-ASCII components left free by the exemption
        // stay exempt in both composed (NFC) and decomposed (NFD) forms.
        for free in [
            "caf\u{e9}/.gitignore",
            "cafe\u{301}/.gitignore",
            ".codeflow/git-hooks/caf\u{e9}",
            ".codeflow/git-hooks/cafe\u{301}",
        ] {
            let exact_path = exact(free.as_bytes()).unwrap();
            assert!(
                exempt(&exact_path),
                "free component must stay exempt: {free}"
            );
        }
        assert!(!exempt("deep/.codeflow/policy.json"));
        assert!(!exempt(".codeflow/git-hooks/deep/file"));
    }

    #[test]
    fn exceptions_allowances_and_exemptions_match_exact_spelling_only() {
        // except_under: ASCII case difference does not waive a blocked name.
        let p = policy(json!({
            "blocked_names": [
                {"pattern": "*.pem", "except_under": ["safe"], "reason": "public"}
            ]
        }));
        assert!(!p.name_hit(&exact(b"safe/cert.pem").unwrap()));
        assert!(!p.name_hit(&exact(b"safe/CERT.PEM").unwrap()));
        assert!(p.name_hit(&exact(b"Safe/cert.pem").unwrap()));
        assert!(p.name_hit(&exact(b"SAFE/cert.pem").unwrap()));

        // except_under: Unicode NFC vs NFD difference does not waive a blocked name.
        let p = policy(json!({
            "blocked_names": [
                {"pattern": "*.pem", "except_under": ["caf\u{e9}"], "reason": "public"}
            ]
        }));
        assert!(!p.name_hit(&exact("caf\u{e9}/cert.pem".as_bytes()).unwrap()));
        assert!(p.name_hit(&exact("cafe\u{301}/cert.pem".as_bytes()).unwrap()));

        // protected_paths allow: ASCII case difference does not waive a protected prefix.
        let p = policy(json!({
            "protected_paths": [
                {"prefix": "private", "allow": [{"path": "private/safe", "reason": "public"}]}
            ]
        }));
        assert!(!p.protected_hit(&exact(b"private/safe/file").unwrap()));
        assert!(p.protected_hit(&exact(b"private/Safe/file").unwrap()));
        assert!(p.protected_hit(&exact(b"Private/safe/file").unwrap()));
        assert!(p.protected_hit(&exact(b"PRIVATE/x").unwrap()));

        // protected_paths allow: Unicode NFC vs NFD difference does not waive a protected prefix.
        let p = policy(json!({
            "protected_paths": [
                {"prefix": "caf\u{e9}", "allow": [{"path": "caf\u{e9}/public", "reason": "public"}]}
            ]
        }));
        assert!(!p.protected_hit(&exact("caf\u{e9}/public/file".as_bytes()).unwrap()));
        assert!(p.protected_hit(&exact("cafe\u{301}/public/file".as_bytes()).unwrap()));
        assert!(p.protected_hit(&exact("cafe\u{301}/secret/file".as_bytes()).unwrap()));

        // Built-in exemption through staged(): ASCII case variant is not exempt,
        // while exact spelling and composed/decomposed free components stay exempt.
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let hostile = policy(json!({
            "blocked_names": ["*"],
            "protected_paths": [{"prefix": "/", "allow": []}]
        }));
        let judge = |rel: &str| {
            let mut index = repo.index().unwrap();
            index.clear().unwrap();
            let blob = repo.blob(b"data").unwrap();
            let entry = git2::IndexEntry {
                ctime: git2::IndexTime::new(0, 0),
                mtime: git2::IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100_644,
                uid: 0,
                gid: 0,
                file_size: 4,
                id: blob,
                flags: 0,
                flags_extended: 0,
                path: rel.as_bytes().to_vec(),
            };
            index.add(&entry).unwrap();
            index.write().unwrap();
            staged(&repo, &hostile).unwrap()
        };
        assert!(!judge(".CODEFLOW/policy.json").violations.is_empty());
        assert!(!judge("deep/.GITIGNORE").violations.is_empty());
        assert!(judge(".codeflow/policy.json").violations.is_empty());
        assert!(judge("caf\u{e9}/.gitignore").violations.is_empty());
        assert!(judge("cafe\u{301}/.gitignore").violations.is_empty());
        assert!(judge(".codeflow/git-hooks/caf\u{e9}").violations.is_empty());
        assert!(judge(".codeflow/git-hooks/cafe\u{301}")
            .violations
            .is_empty());
    }

    #[test]
    fn composition_unions_denials_intersects_exception_areas_and_keeps_removed_rules() {
        let a = policy(
            json!({"blocked_names":[{"pattern":"*.pem", "except_under":["fixtures"], "reason":"public"}, "target-only"],
            "protected_paths":[{"prefix":"private", "allow":[{"path":"private/examples", "reason":"public"}]}]}),
        );
        let b = policy(
            json!({"blocked_names":[{"pattern":"*.PEM", "except_under":["fixtures/narrow", "new"], "reason":"local"},
                {"pattern":"local-only", "except_under":["/"], "reason":"branch waiver"}],
            "protected_paths":[{"prefix":"private", "allow":[{"path":"private/examples/narrow", "reason":"narrow"}]}]}),
        );
        let merged = compose_paths(a, &b, PathPolicySource::WorkingCopy);
        for path in ["target-only", "local-only", "new/a.pem", "fixtures/a.pem"] {
            assert!(merged.name_hit(path), "{path}");
        }
        assert!(!merged.name_hit("fixtures/narrow/a.pem"));
        assert!(merged.protected_hit("private/examples/x"));
        assert!(!merged.protected_hit("private/examples/narrow/x"));
        let removed = compose_paths(
            merged,
            &policy(json!({"blocked_names":[],"protected_paths":[]})),
            PathPolicySource::WorkingCopy,
        );
        assert!(removed.name_hit("target-only"));
        assert!(removed.protected_hit("private/file"));
    }

    #[test]
    fn defaults_are_exact_and_target_exceptions_can_narrow_them() {
        assert_eq!(
            DEFAULT_NAMES,
            [
                ".env",
                ".env.*",
                "*.env",
                "*.pem",
                "*.key",
                "*.p12",
                "*.pfx",
                "*.jks",
                "*.keystore",
                "id_rsa*",
                "id_dsa*",
                "id_ecdsa*",
                "id_ed25519*",
                ".netrc",
                ".pgpass",
                "*.tfstate",
                "*.tfstate.*",
                "kubeconfig",
                ".kube/config",
                ".aws/credentials",
                "application_default_credentials.json",
                "credentials.json",
                ".credentials.json"
            ]
        );
        assert_eq!(GitPolicy::default().blocked_names, default_names());
        let p = policy(
            json!({"blocked_names":[{"pattern":"*.pem", "except_under":["fixtures"], "reason":"public certificate"}]}),
        );
        assert!(!p.name_hit("fixtures/certificate.pem"));
        assert!(p.name_hit("elsewhere/certificate.pem"));
        assert!(p.name_hit("deploy/id_rsa"));
    }

    #[test]
    fn root_waivers_are_named_and_malformed_rules_refuse() {
        let p = policy(
            json!({"blocked_names":[{"pattern":"*.pem", "except_under":["."], "reason":"public certificates"}],
            "protected_paths":[{"prefix":"private", "allow":[{"path":"/", "reason":"whole rule"}]}]}),
        );
        assert_eq!(p.waivers().len(), 2);
        assert!(!p.name_hit("a.pem"));
        assert!(!p.protected_hit("private/a"));
        for value in [
            json!({"blocked_names":["["]}),
            json!({"blocked_names":["../bad"]}),
            json!({"blocked_names":[{"pattern":"*.pem", "except_under":["x"], "reason":""}]}),
            json!({"protected_paths":[{"prefix":"a/../b", "allow":[]}]}),
            json!({"protected_paths":[{"prefix":"a", "allow":[{"path":"x", "reason":""}]}]}),
        ] {
            let git = serde_json::from_value(value).unwrap();
            assert!(PathPolicy::from_git(&git).is_err());
        }
    }
}
