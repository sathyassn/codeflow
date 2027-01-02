//! Release an unlanded task claim branch (`codeflow work release <id>`).
//!
//! Verifies the task record is eligible (never `complete`, `in_progress`, or
//! landed/merged), requires recorded claim provenance
//! (`refs/codeflow/claims/<branch>`), verifies zero commits were added beyond
//! the recorded claim base (including on live `origin` under `--remote`),
//! preserves any dirty linked-worktree changes in a verified no-clobber
//! recovery bundle under `<commondir>/codeflow/recovery/` before cleaning or
//! detaching, and deletes the remote branch (first, with `--force-with-lease`,
//! when `--remote` is set), local direct branch (`update-ref --no-deref -d`),
//! and finally claim metadata (only when no local or remaining remote branch
//! exists). Protected branches (`main`, `master`, `integration/*`, and
//! configured `git.protected_branches`), symbolic refs, the primary/root
//! checkout, and the invoking checkout can never be released or mutated.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use base64::Engine as _;
use git2::{Oid, ReferenceType, Repository};
use serde::{Deserialize, Serialize};

use crate::absence;
use crate::contained::Tree;
use crate::git::remote_query::{self, QueryLimits};
use crate::git::GitName;
use crate::hooks::policy::Policy;
use crate::scaffold::sha256_hex;
use crate::worktree_inventory::{self, WorktreeWork};

use super::claim_base;
use super::history;
use super::readiness;
use super::work_start::{self, parse_record, records_from_tree, Record, RecordKind};

/// Maximum unmerged commit SHAs named directly in a refusal message.
const MAX_SHOWN_COMMITS: usize = 20;

/// Schema version for recovery bundle `manifest.json`.
const RECOVERY_MANIFEST_VERSION: u32 = 1;

/// One verified artifact file persisted inside a recovery bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryArtifact {
    pub kind: String,
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: usize,
}

/// Verified recovery bundle written for one dirty worktree before cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryBundle {
    pub worktree: PathBuf,
    pub dir: PathBuf,
    pub manifest_path: PathBuf,
    pub manifest_sha256: String,
    pub staged_patch: Option<PathBuf>,
    pub unstaged_patch: Option<PathBuf>,
    pub untracked_files: Vec<String>,
    pub artifacts: Vec<RecoveryArtifact>,
    /// The files whose system marks the bundle does not save. After the
    /// reset only the copy moved aside still carries them.
    pub lost_marks: Vec<LostMarks>,
}

/// A file the reset rewrites or removes, and the marks the system set on it
/// (`SYSTEM_SET_ATTRIBUTES`) that the recovery bundle does not save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostMarks {
    pub path: String,
    pub marks: Vec<String>,
}

impl fmt::Display for LostMarks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.path, self.marks.join(", "))
    }
}

/// Summary of what `work release` performed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ReleaseOutcome {
    pub task_id: String,
    pub branch: String,
    pub target: String,
    pub local_deleted: bool,
    pub remote_deleted: bool,
    pub remote_remaining: bool,
    pub claim_ref_deleted: bool,
    pub detached_worktrees: Vec<PathBuf>,
    pub recovery_bundles: Vec<RecoveryBundle>,
    /// Untracked entries that the recovery bundle does not hold, such as an
    /// empty folder or a file that appeared after the capture. Release
    /// leaves them where they are and names them, as `<worktree>: <path>`.
    pub left_in_place: Vec<String>,
}

/// Structured error returned by [`release`], always preserving every recovery
/// bundle persisted prior to failure along with step progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseError {
    pub message: String,
    pub recovery_bundles: Vec<RecoveryBundle>,
    pub completed_steps: Vec<String>,
    pub failed_step: Option<String>,
}

impl ReleaseError {
    fn simple(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            recovery_bundles: Vec::new(),
            completed_steps: Vec::new(),
            failed_step: None,
        }
    }

    fn with_state(
        message: impl Into<String>,
        recovery_bundles: Vec<RecoveryBundle>,
        completed_steps: Vec<String>,
        failed_step: impl Into<String>,
    ) -> Self {
        Self {
            message: message.into(),
            recovery_bundles,
            completed_steps,
            failed_step: Some(failed_step.into()),
        }
    }
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ReleaseError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PatchRecord {
    file: String,
    sha256: String,
    bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum UntrackedRecord {
    File {
        path: String,
        path_bytes_base64: String,
        bundle_file: String,
        mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unix_mode: Option<u32>,
        sha256: String,
        bytes: usize,
    },
    Symlink {
        path: String,
        path_bytes_base64: String,
        target: String,
        target_bytes_base64: String,
        target_sha256: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RecoveryManifest {
    version: u32,
    task_id: String,
    branch: String,
    commit: String,
    worktree: String,
    created: String,
    status: Vec<String>,
    staged_patch: Option<PatchRecord>,
    unstaged_patch: Option<PatchRecord>,
    untracked: Vec<UntrackedRecord>,
}

/// Release the claim branch of `task_id`.
///
/// # Errors
///
/// Refuses protected branches, invalid task ids, symbolic refs, missing or
/// ambiguous claim branches, `complete` / `in_progress` / missing task records,
/// missing or mismatched claim provenance, merged or fast-forward landed
/// branches, branches holding unmerged commits (locally or on live `origin`),
/// primary/root or invoking checkouts, symlinked or escaping recovery paths,
/// unsupported special files, failed recovery verification, or failed Git
/// mutations. Any persisted recovery bundles and their SHA-256 digests are
/// always returned inside [`ReleaseError`].
pub fn release(
    repo_root: &Path,
    task_id: &str,
    delete_remote: bool,
) -> Result<ReleaseOutcome, ReleaseError> {
    release_naming_marks(repo_root, task_id, delete_remote, &mut |_, _| {})
}

/// [`release`], which calls `name_marks` with a worktree and the files in it
/// whose system marks will be lost, before anything is deleted or reset.
///
/// # Errors
///
/// As [`release`].
#[allow(clippy::too_many_lines)]
pub fn release_naming_marks(
    repo_root: &Path,
    task_id: &str,
    delete_remote: bool,
    name_marks: &mut dyn FnMut(&Path, &[LostMarks]),
) -> Result<ReleaseOutcome, ReleaseError> {
    let (policy, _) = Policy::load_effective(repo_root).map_err(ReleaseError::simple)?;

    if is_protected_branch_floor(repo_root, &policy, task_id) {
        return Err(ReleaseError::simple(format!(
            "refusing to release protected branch '{}'",
            crate::git::display_text(task_id)
        )));
    }
    if !super::is_valid_task_format_id(task_id) {
        return Err(ReleaseError::simple(format!(
            "'{}' is not a valid task id (expected TSK-NNN)",
            crate::git::display_text(task_id)
        )));
    }

    let judgment = history::judgment();
    let repo =
        Repository::discover(repo_root).map_err(|error| ReleaseError::simple(error.to_string()))?;
    history::check(&repo).map_err(|error| ReleaseError::simple(error.to_string()))?;

    let limits = QueryLimits::from_git(&policy.git);
    let located = locate_claim_branch(repo_root, &repo, &policy, task_id, delete_remote, limits)
        .map_err(ReleaseError::simple)?;
    let branch = located.name.rule_text().map_err(|_| {
        ReleaseError::simple(format!(
            "claim branch '{}' is not valid UTF-8 and cannot be released safely",
            located.name.display()
        ))
    })?;

    if is_protected_branch_floor(repo_root, &policy, branch) {
        return Err(ReleaseError::simple(format!(
            "refusing to release protected branch '{}'",
            crate::git::display_text(branch)
        )));
    }
    if !branch.starts_with("task/") {
        return Err(ReleaseError::simple(format!(
            "refusing to release non-claim branch '{}' (expected task/{task_id}-*)",
            crate::git::display_text(branch)
        )));
    }

    if delete_remote {
        if located.local_oid.is_none() && located.live_origin_oid.is_none() {
            return Err(ReleaseError::simple(format!(
                "no claim branch '{branch}' exists locally or on origin for {task_id}"
            )));
        }
    } else if located.local_oid.is_none() {
        return Err(ReleaseError::simple(format!(
            "no local claim branch '{branch}' for {task_id}; remote branch 'origin/{branch}' exists — pass `--remote` to delete it on origin"
        )));
    }

    let target = resolve_release_target(repo_root, &repo, task_id).map_err(ReleaseError::simple)?;
    verify_task_eligibility(repo_root, &repo, task_id, &target).map_err(ReleaseError::simple)?;

    // Require recorded claim provenance: a bare task/TSK-NNN-* branch name
    // without refs/codeflow/claims/<branch> cannot prove claim provenance.
    let recorded_base = claim_base::recorded(repo_root, task_id, branch, &target.declared)
        .map_err(ReleaseError::simple)?
        .ok_or_else(|| {
            ReleaseError::simple(format!(
                "refusing to release '{branch}': no recorded claim base (refs/codeflow/claims/{branch}) exists to prove claim provenance"
            ))
        })?;
    let base_oid = Oid::from_str(&recorded_base.revision)
        .map_err(|error| ReleaseError::simple(error.to_string()))?;
    repo.find_commit(base_oid).map_err(|error| {
        ReleaseError::simple(format!(
            "recorded claim base {} is missing from this clone: {error}",
            recorded_base.revision
        ))
    })?;

    // Check whether `origin` is configured so local-only releases retain
    // claim provenance whenever remote branch absence is not proven.
    let has_origin_remote = match repo.find_remote("origin") {
        Ok(_) => true,
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => {
            return Err(ReleaseError::simple(format!(
                "cannot inspect remote 'origin': {error}"
            )));
        }
    };

    // Inspect worktrees via worktree_inventory and refuse primary/root or
    // invoking checkouts BEFORE `--remote` fetches any objects from `origin`.
    let matching_worktrees =
        inspect_matching_worktrees(repo_root, &repo, branch).map_err(ReleaseError::simple)?;

    let mut dirty_worktrees = Vec::new();
    for work in &matching_worktrees {
        if !work.not_recoverable.is_empty() {
            return Err(ReleaseError::simple(format!(
                "worktree '{}' on '{branch}' cannot be inspected safely: {}",
                crate::git::display_path(&work.path),
                work.not_recoverable.join("; ")
            )));
        }
        scan_worktree_for_unsupported_entries(&work.path).map_err(ReleaseError::simple)?;
        if is_worktree_dirty(work).map_err(ReleaseError::simple)? {
            dirty_worktrees.push(work.path.clone());
        }
    }

    if let Some(oid) = located.local_oid {
        verify_zero_unmerged_commits(
            &repo,
            "local branch",
            branch,
            oid,
            target.tip,
            &target.shown,
            base_oid,
        )
        .map_err(ReleaseError::simple)?;
    }

    // If `--remote` found a live branch on `origin` whose commit is missing
    // locally, fetch its objects into the object store (no tracking ref
    // writes) and reopen the repository so ODB lookups see the fetched commit.
    let repo = if let Some(live_oid) = located.live_origin_oid {
        ensure_remote_commit_available(repo_root, &repo, branch, live_oid, limits)
            .map_err(ReleaseError::simple)?
    } else {
        repo
    };

    let remote_verify_oid = if delete_remote {
        located.live_origin_oid
    } else {
        located.tracking_origin_oid
    };
    if let Some(oid) = remote_verify_oid {
        let remote_shown = format!("origin/{branch}");
        let label = if delete_remote {
            "remote branch"
        } else {
            "remote-tracking branch"
        };
        verify_zero_unmerged_commits(
            &repo,
            label,
            &remote_shown,
            oid,
            target.tip,
            &target.shown,
            base_oid,
        )
        .map_err(ReleaseError::simple)?;
    }

    // Capture and verify recovery bundles for every dirty worktree BEFORE
    // any remote delete, worktree reset/clean/detach, or ref deletion.
    let claim_commit = located
        .local_oid
        .or(located.live_origin_oid)
        .or(located.tracking_origin_oid)
        .ok_or_else(|| {
            ReleaseError::simple(format!(
                "internal error: claim branch '{branch}' resolved with no commit"
            ))
        })?;
    let mut recovery_bundles = Vec::new();
    let mut captured_snapshots: BTreeMap<PathBuf, WorktreeStateSnapshot> = BTreeMap::new();
    let mut completed_steps = Vec::new();
    if !dirty_worktrees.is_empty() {
        let recovery_tree = prepare_recovery_tree(&repo).map_err(|error| {
            ReleaseError::with_state(
                error,
                recovery_bundles.clone(),
                completed_steps.clone(),
                "prepare recovery directory",
            )
        })?;
        for work in &matching_worktrees {
            if dirty_worktrees.contains(&work.path) {
                let (bundle, snapshot) = capture_and_verify_recovery_bundle(
                    &recovery_tree,
                    task_id,
                    branch,
                    claim_commit,
                    work,
                )
                .map_err(|error| {
                    ReleaseError::with_state(
                        error,
                        recovery_bundles.clone(),
                        completed_steps.clone(),
                        format!(
                            "capture recovery bundle for '{}'",
                            crate::git::display_path(&work.path)
                        ),
                    )
                })?;
                completed_steps.push(format!(
                    "captured recovery bundle for '{}'",
                    crate::git::display_path(&work.path)
                ));
                if !bundle.lost_marks.is_empty() {
                    name_marks(&work.path, &bundle.lost_marks);
                }
                captured_snapshots.insert(work.path.clone(), snapshot);
                recovery_bundles.push(bundle);
            }
        }
    }

    // Drop the read-only history judgment before performing Git mutations.
    drop(judgment);

    // Execute mutations in minimal, resumable order:
    // 1. Remote lease-CAS delete FIRST (if --remote and live remote ref exists),
    //    so a rejected remote lease leaves zero local mutation.
    let mut remote_deleted = false;
    let mut remote_remaining = false;
    if delete_remote {
        if let Some(live_oid) = located.live_origin_oid {
            git(
                repo_root,
                &[
                    "push",
                    "--quiet",
                    &format!("--force-with-lease=refs/heads/{branch}:{live_oid}"),
                    "origin",
                    &format!(":refs/heads/{branch}"),
                ],
            )
            .map_err(|error| {
                ReleaseError::with_state(
                    error,
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!("delete remote branch origin/{branch}"),
                )
            })?;
            remote_deleted = true;
            completed_steps.push(format!("deleted remote branch origin/{branch}"));
        }
    } else if located.tracking_origin_oid.is_some() {
        remote_remaining = true;
    }

    // 2. Re-verify direct local ref OID, each worktree's HEAD, and its live
    //    dirty/clean state right before mutating/cleaning/detaching it.
    let mut detached_worktrees = Vec::new();
    let mut left_in_place = Vec::new();
    for work in &matching_worktrees {
        let expected_local_oid = located.local_oid.ok_or_else(|| {
            ReleaseError::with_state(
                format!(
                    "internal error: worktree '{}' is on '{branch}' without a local branch OID",
                    crate::git::display_path(&work.path)
                ),
                recovery_bundles.clone(),
                completed_steps.clone(),
                format!("verify worktree '{}'", crate::git::display_path(&work.path)),
            )
        })?;
        verify_ref_and_worktree_unchanged(repo_root, branch, expected_local_oid, &work.path)
            .map_err(|error| {
                ReleaseError::with_state(
                    error,
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!("verify worktree '{}'", crate::git::display_path(&work.path)),
                )
            })?;
        let was_dirty = dirty_worktrees.contains(&work.path);
        if was_dirty {
            let expected_snapshot = captured_snapshots.get(&work.path).ok_or_else(|| {
                ReleaseError::with_state(
                    format!(
                        "internal error: missing captured snapshot for dirty worktree '{}'",
                        crate::git::display_path(&work.path)
                    ),
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!(
                        "verify captured state for '{}'",
                        crate::git::display_path(&work.path)
                    ),
                )
            })?;
            let marks_now = verify_worktree_matches_snapshot(&work.path, expected_snapshot)
                .map_err(|error| {
                    ReleaseError::with_state(
                        error,
                        recovery_bundles.clone(),
                        completed_steps.clone(),
                        format!(
                            "verify captured state for '{}'",
                            crate::git::display_path(&work.path)
                        ),
                    )
                })?;
            // A mark the system set since the capture is named before the reset too.
            if let Some(bundle) = recovery_bundles
                .iter_mut()
                .find(|bundle| bundle.worktree == work.path)
            {
                let new: Vec<LostMarks> = marks_now
                    .into_iter()
                    .filter(|lost| !bundle.lost_marks.contains(lost))
                    .collect();
                if !new.is_empty() {
                    name_marks(&work.path, &new);
                    bundle
                        .lost_marks
                        .retain(|old| new.iter().all(|lost| lost.path != old.path));
                    bundle.lost_marks.extend(new);
                }
            }
            let stopped = |error: String, step: &str| {
                ReleaseError::with_state(
                    error,
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!("{step} '{}'", crate::git::display_path(&work.path)),
                )
            };
            let bundle_dir = recovery_bundles
                .iter()
                .find(|bundle| bundle.worktree == work.path)
                .map(|bundle| bundle.dir.clone())
                .ok_or_else(|| {
                    stopped(
                        "internal error: no recovery bundle for this worktree".to_string(),
                        "move files aside in",
                    )
                })?;
            let mut moved_dir = bundle_dir.into_os_string();
            moved_dir.push(".moved");
            let aside = move_aside(&work.path, expected_snapshot, Path::new(&moved_dir))
                .map_err(|error| stopped(error, "move files aside in"))?;
            ensure_paths_still_empty(&work.path, expected_snapshot, &aside)
                .map_err(|error| stopped(error, "look once more at"))?;
            // Every later failure names the list, which stays with the copies.
            let with_list = |error: String| {
                format!(
                    "{error}; the files moved aside are kept, and the list of moved copies is {}",
                    crate::git::display_path(&aside.list)
                )
            };
            git(&work.path, &["reset", "--hard", "--quiet", "HEAD"]).map_err(|error| {
                ReleaseError::with_state(
                    with_list(error),
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!("reset worktree '{}'", crate::git::display_path(&work.path)),
                )
            })?;
            let left = finish_after_reset(&work.path, &aside).map_err(|error| {
                ReleaseError::with_state(
                    with_list(error),
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!("clean worktree '{}'", crate::git::display_path(&work.path)),
                )
            })?;
            left_in_place.extend(
                left.into_iter()
                    .map(|entry| format!("{}: {entry}", crate::git::display_path(&work.path))),
            );
        } else {
            verify_worktree_still_clean(&work.path).map_err(|error| {
                ReleaseError::with_state(
                    error,
                    recovery_bundles.clone(),
                    completed_steps.clone(),
                    format!(
                        "recheck worktree '{}'",
                        crate::git::display_path(&work.path)
                    ),
                )
            })?;
        }
        // Detach to the branch's own verified commit (`expected_local_oid`),
        // not `target.tip`, so zero tracked files move and uncaptured ignored
        // files can never be overwritten.
        let detach_target = expected_local_oid.to_string();
        git(
            &work.path,
            &["checkout", "--detach", "--quiet", &detach_target],
        )
        .map_err(|error| {
            ReleaseError::with_state(
                error,
                recovery_bundles.clone(),
                completed_steps.clone(),
                format!("detach worktree '{}'", crate::git::display_path(&work.path)),
            )
        })?;
        detached_worktrees.push(work.path.clone());
        completed_steps.push(format!(
            "detached worktree '{}'",
            crate::git::display_path(&work.path)
        ));
    }

    // 3. A released claim may not repeat its push, also when its claim ref
    //    stays (step 4) and a branch gets this name again. Then the atomic
    //    no-deref CAS delete of the local direct branch ref.
    claim_base::set_unpushed(repo_root, branch, None).map_err(|error| {
        ReleaseError::with_state(
            error,
            recovery_bundles.clone(),
            completed_steps.clone(),
            format!("remove the unpushed mark of {branch}"),
        )
    })?;
    let mut local_deleted = false;
    if let Some(oid) = located.local_oid {
        git(
            repo_root,
            &[
                "update-ref",
                "--no-deref",
                "-d",
                &format!("refs/heads/{branch}"),
                &oid.to_string(),
            ],
        )
        .map_err(|error| {
            ReleaseError::with_state(
                error,
                recovery_bundles.clone(),
                completed_steps.clone(),
                format!("delete local branch {branch}"),
            )
        })?;
        local_deleted = true;
        completed_steps.push(format!("deleted local branch {branch}"));
    }

    // 4. Delete claim_base metadata LAST, and ONLY when remote absence is
    //    established: either no `origin` remote exists, or `--remote` queried
    //    live `origin` and confirmed the remote branch was deleted or absent.
    let retain_claim_ref = !delete_remote && has_origin_remote;
    let claim_ref_deleted = if retain_claim_ref {
        false
    } else {
        claim_base::delete(repo_root, branch).map_err(|error| {
            ReleaseError::with_state(
                error,
                recovery_bundles.clone(),
                completed_steps.clone(),
                format!("delete claim metadata refs/codeflow/claims/{branch}"),
            )
        })?
    };

    Ok(ReleaseOutcome {
        task_id: task_id.to_string(),
        branch: branch.to_string(),
        target: target.shown,
        local_deleted,
        remote_deleted,
        remote_remaining,
        claim_ref_deleted,
        detached_worktrees,
        recovery_bundles,
        left_in_place,
    })
}

/// Hardcoded protected-branch floor plus configured policy protection.
/// `main`, `master`, and `integration/*` can never be released even if
/// `.codeflow/policy.json` is misconfigured.
fn is_protected_branch_floor(repo_root: &Path, policy: &Policy, branch: &str) -> bool {
    let lower = branch.to_ascii_lowercase();
    let folded = branch.to_uppercase().to_lowercase();
    let hardcoded = |name: &str| {
        matches!(name, "main" | "master" | "integration") || name.starts_with("integration/")
    };
    hardcoded(branch)
        || hardcoded(&lower)
        || hardcoded(&folded)
        || readiness::is_landing_target(branch)
        || readiness::is_live_integration_line(repo_root, branch)
        || policy.git.branch_is_protected_any_case(branch)
        || policy.git.branch_folds_onto_protected(branch)
        || policy.git.agent_push_refusal(branch).is_some()
}

struct LocatedClaim {
    name: GitName,
    local_oid: Option<Oid>,
    tracking_origin_oid: Option<Oid>,
    live_origin_oid: Option<Oid>,
}

fn matches_task_prefix(branch: &GitName, prefixes: &[String], task_id: &str) -> bool {
    let needle = format!("{task_id}-");
    if let Some(rest) = branch.strip_prefix(b"task/") {
        if rest.starts_with(needle.as_bytes()) {
            return true;
        }
    }
    for prefix in prefixes {
        if let Some(rest) = branch.strip_prefix(prefix.as_bytes()) {
            if rest.starts_with(needle.as_bytes()) {
                return true;
            }
        }
    }
    false
}

#[derive(Default)]
struct LocatedRefSlot {
    local: Option<Oid>,
    tracking: Option<Oid>,
    live: Option<Oid>,
}

#[allow(clippy::too_many_lines)]
fn locate_claim_branch(
    repo_root: &Path,
    repo: &Repository,
    policy: &Policy,
    task_id: &str,
    delete_remote: bool,
    limits: QueryLimits,
) -> Result<LocatedClaim, String> {
    let mut found: BTreeMap<GitName, LocatedRefSlot> = BTreeMap::new();
    let references = repo.references().map_err(|error| error.to_string())?;
    for entry in references {
        let reference = entry.map_err(|error| error.to_string())?;
        let raw = reference.name_bytes();
        if let Some(local_bytes) = raw.strip_prefix(b"refs/heads/") {
            let name = GitName::from_bytes(local_bytes);
            if !matches_task_prefix(&name, &policy.git.branch_prefixes, task_id) {
                continue;
            }
            if reference.kind() != Some(ReferenceType::Direct) {
                return Err(format!(
                    "refusing to release symbolic local ref 'refs/heads/{}'",
                    name.display()
                ));
            }
            let oid = reference.target().ok_or_else(|| {
                format!(
                    "local ref 'refs/heads/{}' has no direct commit target",
                    name.display()
                )
            })?;
            repo.find_commit(oid).map_err(|error| {
                format!(
                    "local ref 'refs/heads/{}' does not resolve to a commit: {error}",
                    name.display()
                )
            })?;
            let slot = found.entry(name).or_default();
            slot.local = Some(oid);
        } else if let Some(remote_bytes) = raw.strip_prefix(b"refs/remotes/origin/") {
            if remote_bytes == b"HEAD" {
                continue;
            }
            let short = GitName::from_bytes(remote_bytes);
            if !matches_task_prefix(&short, &policy.git.branch_prefixes, task_id) {
                continue;
            }
            if reference.kind() != Some(ReferenceType::Direct) {
                return Err(format!(
                    "refusing to release symbolic remote-tracking ref 'refs/remotes/origin/{}'",
                    short.display()
                ));
            }
            let oid = reference.target().ok_or_else(|| {
                format!(
                    "remote-tracking ref 'refs/remotes/origin/{}' has no direct commit target",
                    short.display()
                )
            })?;
            repo.find_commit(oid).map_err(|error| {
                format!(
                    "remote-tracking ref 'refs/remotes/origin/{}' does not resolve to a commit: {error}",
                    short.display()
                )
            })?;
            let slot = found.entry(short).or_default();
            slot.tracking = Some(oid);
        }
    }

    if delete_remote {
        match repo.find_remote("origin") {
            Ok(_) => {}
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                return Err(
                    "cannot release remote claim branch: remote 'origin' is not configured"
                        .to_string(),
                );
            }
            Err(error) => {
                return Err(format!("cannot inspect remote 'origin': {error}"));
            }
        }
        let live_refs = query_live_origin_task_heads(repo_root, policy, task_id, limits)?;
        for (short, oid) in live_refs {
            let slot = found.entry(short).or_default();
            slot.live = Some(oid);
        }
    }

    if found.is_empty() {
        let scope = if delete_remote {
            " locally or on origin"
        } else {
            ""
        };
        return Err(format!(
            "no claim branch found for {task_id}{scope} (expected task/{task_id}-*)"
        ));
    }
    if found.len() > 1 {
        let names: Vec<String> = found
            .keys()
            .map(|name| name.display().to_string())
            .collect();
        return Err(format!(
            "multiple claim branches match {task_id}: {}; refusing ambiguous release",
            names.join(", ")
        ));
    }
    let (name, slot) = found.into_iter().next().ok_or_else(|| {
        format!("no claim branch found for {task_id} (expected task/{task_id}-*)")
    })?;
    Ok(LocatedClaim {
        name,
        local_oid: slot.local,
        tracking_origin_oid: slot.tracking,
        live_origin_oid: slot.live,
    })
}

fn query_live_origin_task_heads(
    repo_root: &Path,
    policy: &Policy,
    task_id: &str,
    limits: QueryLimits,
) -> Result<Vec<(GitName, Oid)>, String> {
    let answer = remote_query::ls_remote(repo_root, &["--heads", "origin"], limits)
        .map_err(|error| format!("cannot query live remote 'origin' for {task_id}: {error}"))?;
    let mut matches = Vec::new();
    for raw_line in answer.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() {
            continue;
        }
        let (oid_hex, ref_name) = line.split_once('\t').ok_or_else(|| {
            format!(
                "malformed `git ls-remote` line from origin: '{}'",
                crate::git::display_text(line)
            )
        })?;
        let Some(short_str) = ref_name.strip_prefix("refs/heads/") else {
            continue;
        };
        let short = GitName::from_bytes(short_str.as_bytes());
        if !matches_task_prefix(&short, &policy.git.branch_prefixes, task_id) {
            continue;
        }
        let oid = Oid::from_str(oid_hex).map_err(|error| {
            format!(
                "invalid commit id '{}' for origin branch '{}': {error}",
                crate::git::display_text(oid_hex),
                short.display()
            )
        })?;
        matches.push((short, oid));
    }
    Ok(matches)
}

fn ensure_remote_commit_available(
    repo_root: &Path,
    repo: &Repository,
    branch: &str,
    live_oid: Oid,
    limits: QueryLimits,
) -> Result<Repository, String> {
    match repo.find_commit(live_oid) {
        Ok(_) => Repository::discover(repo_root).map_err(|error| error.to_string()),
        Err(error) if error.code() == git2::ErrorCode::NotFound => {
            let full_ref = format!("refs/heads/{branch}");
            remote_query::fetch_objects(repo_root, "origin", &[&full_ref], limits).map_err(
                |err| {
                    format!(
                        "cannot fetch remote claim branch 'origin/{branch}' for verification: {err}"
                    )
                },
            )?;
            let reopened = Repository::discover(repo_root).map_err(|err| err.to_string())?;
            history::refresh(&reopened);
            history::check(&reopened).map_err(|err| err.to_string())?;
            reopened.find_commit(live_oid).map_err(|err| {
                format!(
                    "remote claim commit {live_oid} on 'origin/{branch}' is still unavailable after fetch: {err}"
                )
            })?;
            Ok(reopened)
        }
        Err(error) => Err(format!(
            "cannot inspect remote claim commit {live_oid} on 'origin/{branch}': {error}"
        )),
    }
}

struct ReleaseTarget {
    declared: String,
    shown: String,
    tip: Oid,
}

fn shown_ref(target: &str) -> String {
    target
        .strip_prefix("refs/remotes/")
        .or_else(|| target.strip_prefix("refs/heads/"))
        .unwrap_or(target)
        .to_string()
}

fn resolve_release_target(
    repo_root: &Path,
    repo: &Repository,
    task_id: &str,
) -> Result<ReleaseTarget, String> {
    let declared =
        match super::declared_work_target(repo_root, task_id).map_err(|error| error.to_string())? {
            Some(target) => target,
            None => super::default_work_target(repo_root)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("{task_id} has no declared or default work target"))?,
        };
    let resolved = super::resolve_work_target_checked(repo_root, Some(&declared))
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("target '{declared}' does not resolve here"))?;
    let commit = work_start::target_reference(repo, &resolved.target)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("target '{}' does not resolve to a commit", resolved.target))?;
    Ok(ReleaseTarget {
        declared,
        shown: shown_ref(&resolved.target),
        tip: commit.id(),
    })
}

fn worktree_task_record(repo_root: &Path, task_id: &str) -> Result<Option<Record>, String> {
    let pm = repo_root.join("project-management");
    if crate::absence::proven_absent(&pm)
        .map_err(|error| format!("cannot inspect {}: {error}", crate::git::display_path(&pm)))?
    {
        return Ok(None);
    }
    let expected = format!("{task_id}.md");
    let files = super::layout::task_record_files(&pm).map_err(|error| error.to_string())?;
    for path in files {
        let matches = path
            .file_name()
            .is_some_and(|name| name.as_encoded_bytes() == expected.as_bytes());
        if !matches {
            continue;
        }
        let content = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "cannot read task record {}: {error}",
                crate::git::display_path(&path)
            )
        })?;
        let record = parse_record(&content, RecordKind::Task).map_err(|error| {
            format!(
                "cannot parse task record {}: {error}",
                crate::git::display_path(&path)
            )
        })?;
        return Ok(Some(record));
    }
    Ok(None)
}

fn verify_task_eligibility(
    repo_root: &Path,
    repo: &Repository,
    task_id: &str,
    target: &ReleaseTarget,
) -> Result<(), String> {
    let tree = repo
        .find_commit(target.tip)
        .and_then(|commit| commit.tree())
        .map_err(|error| error.to_string())?;
    let target_records = records_from_tree(repo, &tree).map_err(|error| error.to_string())?;
    let target_record = target_records.get(task_id);
    let local_record = worktree_task_record(repo_root, task_id)?;

    if target_record.is_some_and(|record| record.status == "complete") {
        return Err(format!(
            "task {task_id} is complete on '{}'; completed tasks cannot be released",
            target.shown
        ));
    }
    if local_record
        .as_ref()
        .is_some_and(|record| record.status == "complete")
    {
        return Err(format!(
            "task {task_id} is marked complete in the working tree; completed tasks cannot be released"
        ));
    }
    if local_record
        .as_ref()
        .is_some_and(|record| record.status == "in_progress")
    {
        return Err(format!(
            "task {task_id} has active status 'in_progress' in the working tree; cancel the task before releasing its claim"
        ));
    }

    let authoritative = target_record.or(local_record.as_ref()).ok_or_else(|| {
        format!(
            "task {task_id} has no visible record on '{}' or in the working tree; cannot verify release eligibility",
            target.shown
        )
    })?;

    match authoritative.status.as_str() {
        "cancelled" | "abandoned" | "todo" | "blocked" => Ok(()),
        "in_progress" => Err(format!(
            "task {task_id} has active status 'in_progress' on '{}'; cancel the task before releasing its claim",
            target.shown
        )),
        other => Err(format!(
            "task {task_id} has ineligible status '{}' for release",
            crate::git::display_text(other)
        )),
    }
}

/// Verify that zero commits were added beyond `base_oid`.
///
/// Always checks the recorded claim base BEFORE considering target ancestry:
/// - `claim_oid == base_oid` or `history::descendant_of(repo, base_oid, claim_oid)`
///   is the ONLY proof that zero commits were added beyond the recorded base.
/// - If `claim_oid` is strictly descended from `base_oid` (or diverged from
///   `base_oid`), refuse even if `claim_oid` lies on `target_tip`'s first-parent
///   line (which detects fast-forward landings past the recorded claim base).
fn verify_zero_unmerged_commits(
    repo: &Repository,
    label: &str,
    ref_shown: &str,
    claim_oid: Oid,
    target_tip: Oid,
    target_shown: &str,
    base_oid: Oid,
) -> Result<(), String> {
    if claim_oid == base_oid
        || history::descendant_of(repo, base_oid, claim_oid).map_err(|error| error.to_string())?
    {
        return Ok(());
    }

    let in_target = claim_oid == target_tip
        || history::descendant_of(repo, target_tip, claim_oid)
            .map_err(|error| error.to_string())?;
    let advanced_past_base =
        history::descendant_of(repo, claim_oid, base_oid).map_err(|error| error.to_string())?;

    if in_target {
        if advanced_past_base {
            return Err(format!(
                "refusing to release {label} '{ref_shown}': branch advanced past recorded claim base {base_oid} and already landed on '{target_shown}'"
            ));
        }
        return Err(format!(
            "refusing to release {label} '{ref_shown}': branch diverged from recorded claim base {base_oid} and is already landed on '{target_shown}'"
        ));
    }

    let mut walk = history::revwalk(repo).map_err(|error| error.to_string())?;
    walk.push(claim_oid).map_err(|error| error.to_string())?;
    walk.hide(target_tip).map_err(|error| error.to_string())?;
    walk.hide(base_oid).map_err(|error| error.to_string())?;

    let mut total: usize = 0;
    let mut shown = Vec::new();
    for entry in walk {
        let oid = entry.map_err(|error| error.to_string())?;
        total += 1;
        if shown.len() < MAX_SHOWN_COMMITS {
            shown.push(oid.to_string());
        }
    }
    if total == 0 {
        total = 1;
        shown.push(claim_oid.to_string());
    }
    let noun = if total == 1 { "commit" } else { "commits" };
    let extra = if total > shown.len() {
        format!(" (+{} more)", total - shown.len())
    } else {
        String::new()
    };
    Err(format!(
        "refusing to release {label} '{ref_shown}': holds {total} unmerged {noun} beyond '{target_shown}': {}{extra}",
        shown.join(", ")
    ))
}

fn primary_worktree_path(repo_root: &Path) -> Result<Option<PathBuf>, String> {
    let listing = git_bytes(repo_root, &["worktree", "list", "--porcelain", "-z"])?;
    for record in listing
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>()
        .split(|slice| slice.is_empty())
    {
        if record.is_empty() {
            continue;
        }
        let mut path = None;
        let mut bare = false;
        for field in record {
            if *field == b"bare" {
                bare = true;
            } else if let Some(raw_path) = field.strip_prefix(b"worktree ") {
                let parsed = GitName::from_bytes(raw_path).os_path().map_err(|error| {
                    format!(
                        "cannot represent primary worktree path '{}': {error}",
                        GitName::from_bytes(raw_path).display()
                    )
                })?;
                path = Some(parsed);
            }
        }
        if bare {
            return Ok(None);
        }
        if path.is_some() {
            return Ok(path);
        }
    }
    Ok(None)
}

fn inspect_matching_worktrees(
    repo_root: &Path,
    repo: &Repository,
    branch: &str,
) -> Result<Vec<WorktreeWork>, String> {
    let inventory = worktree_inventory::inventory(repo_root)?;
    let matching: Vec<WorktreeWork> = inventory
        .into_iter()
        .filter(|work| work.branch.as_deref() == Some(branch))
        .collect();
    if matching.is_empty() {
        return Ok(matching);
    }

    let invoking_path = repo.workdir().unwrap_or(repo_root);
    let invoking_canon = std::fs::canonicalize(invoking_path).map_err(|error| {
        format!(
            "cannot canonicalize invoking checkout '{}': {error}",
            crate::git::display_path(invoking_path)
        )
    })?;
    let primary_canon = match primary_worktree_path(repo_root)? {
        Some(path) => Some(std::fs::canonicalize(&path).map_err(|error| {
            format!(
                "cannot canonicalize primary checkout '{}': {error}",
                crate::git::display_path(&path)
            )
        })?),
        None => None,
    };

    for work in &matching {
        if !work.not_recoverable.is_empty() {
            continue;
        }
        let work_canon = std::fs::canonicalize(&work.path).map_err(|error| {
            format!(
                "cannot canonicalize worktree '{}': {error}",
                crate::git::display_path(&work.path)
            )
        })?;
        if primary_canon.as_ref() == Some(&work_canon) {
            return Err(format!(
                "refusing to release '{branch}': checked out in the primary/root checkout '{}'; switch the root checkout to another branch first",
                crate::git::display_path(&work.path)
            ));
        }
        if work_canon == invoking_canon {
            return Err(format!(
                "refusing to release '{branch}': checked out in the invoking checkout '{}'; run `codeflow work release` from another checkout or switch branches first",
                crate::git::display_path(&work.path)
            ));
        }
    }

    Ok(matching)
}

fn verify_ref_and_worktree_unchanged(
    repo_root: &Path,
    branch: &str,
    expected_oid: Oid,
    worktree: &Path,
) -> Result<(), String> {
    let expected_ref = format!("refs/heads/{branch}");
    let fresh_repo = Repository::discover(repo_root).map_err(|error| error.to_string())?;
    let local_ref = fresh_repo.find_reference(&expected_ref).map_err(|error| {
        format!("refusing cleanup: local branch '{expected_ref}' changed before cleanup: {error}")
    })?;
    if local_ref.kind() != Some(ReferenceType::Direct) {
        return Err(format!(
            "refusing cleanup: local branch '{expected_ref}' became a symbolic reference"
        ));
    }
    if local_ref.target() != Some(expected_oid) {
        return Err(format!(
            "refusing cleanup: local branch '{expected_ref}' moved away from verified commit {expected_oid}"
        ));
    }

    let wt_repo = Repository::open(worktree).map_err(|error| {
        format!(
            "cannot inspect worktree '{}' before cleanup: {error}",
            crate::git::display_path(worktree)
        )
    })?;
    let wt_head = wt_repo.find_reference("HEAD").map_err(|error| {
        format!(
            "cannot inspect HEAD of worktree '{}': {error}",
            crate::git::display_path(worktree)
        )
    })?;
    if wt_head.kind() != Some(ReferenceType::Symbolic) {
        return Err(format!(
            "refusing cleanup: worktree '{}' is no longer attached to '{branch}'",
            crate::git::display_path(worktree)
        ));
    }
    let target_bytes = wt_head.symbolic_target_bytes().ok_or_else(|| {
        format!(
            "refusing cleanup: worktree '{}' HEAD has no symbolic target",
            crate::git::display_path(worktree)
        )
    })?;
    if target_bytes != expected_ref.as_bytes() {
        return Err(format!(
            "refusing cleanup: worktree '{}' switched away from '{branch}'",
            crate::git::display_path(worktree)
        ));
    }
    let head_oid = wt_repo
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|error| {
            format!(
                "cannot resolve HEAD commit of worktree '{}': {error}",
                crate::git::display_path(worktree)
            )
        })?
        .id();
    if head_oid != expected_oid {
        return Err(format!(
            "refusing cleanup: worktree '{}' HEAD moved from {expected_oid} to {head_oid}",
            crate::git::display_path(worktree)
        ));
    }
    Ok(())
}

fn is_worktree_dirty(work: &WorktreeWork) -> Result<bool, String> {
    if !work.uncommitted.is_empty() {
        return Ok(true);
    }
    let raw = git_bytes(
        &work.path,
        &["status", "--porcelain=v1", "--untracked-files=all", "-z"],
    )?;
    Ok(!raw.is_empty())
}

/// Walk non-ignored entries of `worktree` without following symlinks and fail
/// closed on any special file (FIFO, socket, block/char device) or unreadable
/// directory that `git status` / `git ls-files` would silently skip.
fn scan_worktree_for_unsupported_entries(worktree: &Path) -> Result<(), String> {
    let wt_repo = Repository::open(worktree).map_err(|error| {
        format!(
            "cannot inspect worktree '{}': {error}",
            crate::git::display_path(worktree)
        )
    })?;
    scan_dir_for_unsupported_entries(&wt_repo, worktree, worktree)
}

fn scan_dir_for_unsupported_entries(
    wt_repo: &Repository,
    worktree_root: &Path,
    dir: &Path,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|error| {
        format!(
            "cannot read worktree directory '{}': {error}",
            crate::git::display_path(dir)
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "cannot read entry in '{}': {error}",
                crate::git::display_path(dir)
            )
        })?;
        let name = entry.file_name();
        if dir == worktree_root && name == OsStr::new(".git") {
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|error| {
            format!(
                "cannot inspect worktree entry '{}': {error}",
                crate::git::display_path(&path)
            )
        })?;
        match classify_entry(&path, &meta)? {
            EntryKind::Symlink | EntryKind::RegularFile => {}
            EntryKind::Directory => {
                let rel = path.strip_prefix(worktree_root).map_err(|error| {
                    format!(
                        "cannot compute relative path for '{}': {error}",
                        crate::git::display_path(&path)
                    )
                })?;
                if wt_repo.is_path_ignored(rel).map_err(|error| {
                    format!(
                        "cannot check ignore status for '{}': {error}",
                        crate::git::display_path(&path)
                    )
                })? {
                    continue;
                }
                scan_dir_for_unsupported_entries(wt_repo, worktree_root, &path)?;
            }
            EntryKind::Unsupported(kind) => {
                return Err(format!(
                    "refusing to release worktree '{}': entry '{}' is an unsupported {kind}",
                    crate::git::display_path(worktree_root),
                    crate::git::display_path(&path)
                ));
            }
        }
    }
    Ok(())
}

fn compact_utc_timestamp(now: SystemTime) -> String {
    super::rfc3339_at(now)
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect()
}

fn prepare_recovery_tree(repo: &Repository) -> Result<Tree, String> {
    let commondir_canon = std::fs::canonicalize(repo.commondir()).map_err(|error| {
        format!(
            "cannot canonicalize repository common directory '{}': {error}",
            crate::git::display_path(repo.commondir())
        )
    })?;
    // Pre-check existing `codeflow` and `codeflow/recovery` components without
    // following symlinks, so a symlinked ancestor is rejected with an explicit
    // symlink error before any directory or file is created.
    let codeflow_path = commondir_canon.join("codeflow");
    if let Some(meta) = absence::symlink_metadata_optional(&codeflow_path).map_err(|error| {
        format!(
            "cannot inspect recovery directory '{}': {error}",
            crate::git::display_path(&codeflow_path)
        )
    })? {
        match classify_entry(&codeflow_path, &meta)? {
            EntryKind::Directory => {}
            EntryKind::Symlink => {
                return Err(format!(
                    "refusing to write recovery artifacts through symlinked directory '{}'",
                    crate::git::display_path(&codeflow_path)
                ));
            }
            _ => {
                return Err(format!(
                    "refusing to use non-directory recovery path '{}'",
                    crate::git::display_path(&codeflow_path)
                ));
            }
        }
    }
    let recovery_path = codeflow_path.join("recovery");
    if let Some(meta) = absence::symlink_metadata_optional(&recovery_path).map_err(|error| {
        format!(
            "cannot inspect recovery directory '{}': {error}",
            crate::git::display_path(&recovery_path)
        )
    })? {
        match classify_entry(&recovery_path, &meta)? {
            EntryKind::Directory => {}
            EntryKind::Symlink => {
                return Err(format!(
                    "refusing to write recovery artifacts through symlinked directory '{}'",
                    crate::git::display_path(&recovery_path)
                ));
            }
            _ => {
                return Err(format!(
                    "refusing to use non-directory recovery path '{}'",
                    crate::git::display_path(&recovery_path)
                ));
            }
        }
    }
    Tree::open(&commondir_canon).map_err(|error| {
        format!(
            "cannot open confined recovery root '{}': {error}",
            crate::git::display_path(&commondir_canon)
        )
    })
}

fn pick_noclobber_bundle_rel(
    recovery_tree: &Tree,
    task_id: &str,
    compact_ts: &str,
) -> Result<String, String> {
    let base_dir = recovery_tree.path().join("codeflow").join("recovery");
    for attempt in 0u32..1000 {
        let dir_name = if attempt == 0 {
            format!("{task_id}-{compact_ts}")
        } else {
            format!("{task_id}-{compact_ts}-{attempt}")
        };
        let candidate = base_dir.join(&dir_name);
        match absence::symlink_metadata_optional(&candidate).map_err(|error| {
            format!(
                "cannot inspect recovery bundle target '{}': {error}",
                crate::git::display_path(&candidate)
            )
        })? {
            Some(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "refusing symlinked recovery bundle target '{}'",
                    crate::git::display_path(&candidate)
                ));
            }
            Some(_) => {}
            None => return Ok(format!("codeflow/recovery/{dir_name}")),
        }
    }
    Err(format!(
        "exhausted recovery bundle names for {task_id} in '{}'",
        crate::git::display_path(&base_dir)
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorktreeStateSnapshot {
    status_porcelain_sha256: String,
    staged_diff_sha256: Option<String>,
    unstaged_diff_sha256: Option<String>,
    untracked: Vec<UntrackedStateEntry>,
    /// The raw state of every changed tracked path on disk (file bytes or
    /// link target), so a copy moved aside before the reset can be compared
    /// with what was checked. A changed path missing from disk has none.
    tracked: Vec<UntrackedStateEntry>,
    /// Every changed tracked path, also those missing from disk.
    tracked_paths: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UntrackedStateEntry {
    File {
        path_bytes: Vec<u8>,
        mode: &'static str,
        unix_mode: Option<u32>,
        sha256: String,
        bytes: usize,
    },
    Symlink {
        path_bytes: Vec<u8>,
        target_bytes: Vec<u8>,
        target_sha256: String,
    },
}

struct CapturedUntrackedFile {
    record: UntrackedRecord,
    bundle_file: String,
    bytes: Vec<u8>,
}

enum CapturedUntracked {
    File(CapturedUntrackedFile),
    Symlink(UntrackedRecord),
}

struct CapturedWorktreePayload {
    staged_diff: Vec<u8>,
    unstaged_diff: Vec<u8>,
    untracked_names: Vec<String>,
    captured_untracked: Vec<CapturedUntracked>,
    snapshot: WorktreeStateSnapshot,
    lost_marks: Vec<LostMarks>,
}

#[allow(clippy::too_many_lines)]
fn capture_worktree_payload(worktree: &Path) -> Result<CapturedWorktreePayload, String> {
    let unmerged = git_bytes(worktree, &["ls-files", "--unmerged", "-z"])?;
    if !unmerged.is_empty() {
        return Err(format!(
            "refusing to clean worktree '{}': unresolved merge conflicts exist in the index",
            crate::git::display_path(worktree)
        ));
    }

    let status_porcelain = git_bytes(
        worktree,
        &["status", "--porcelain=v1", "--untracked-files=all", "-z"],
    )?;
    refuse_ignored_in_the_way(worktree)?;
    // Capture index vs HEAD and working tree vs index independently so staged
    // content is never lost when a file has different or cancelling edits.
    let staged_diff = neutral_patch(worktree, true)?;
    let unstaged_diff = neutral_patch(worktree, false)?;
    let untracked_raw = git_bytes(
        worktree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    let untracked_paths: Vec<GitName> = untracked_raw
        .split(|byte| *byte == 0)
        .filter(|slice| !slice.is_empty())
        .map(GitName::from_bytes)
        .collect();

    if staged_diff.is_empty() && unstaged_diff.is_empty() && untracked_paths.is_empty() {
        return Err(format!(
            "refusing to clean dirty worktree '{}': failed to capture uncommitted changes",
            crate::git::display_path(worktree)
        ));
    }

    // Read and validate every untracked entry BEFORE creating the bundle or
    // writing anything, failing closed on special file types or read errors.
    let mut captured_untracked = Vec::new();
    let mut snapshot_untracked = Vec::new();
    let mut untracked_names = Vec::new();
    let mut file_seq: usize = 0;
    for rel_name in &untracked_paths {
        let path_string = match rel_name.rule_text() {
            Ok(text) => text.to_string(),
            Err(_) => rel_name.display().to_string(),
        };
        let path_bytes = rel_name.bytes().to_vec();
        let path_bytes_base64 = base64::engine::general_purpose::STANDARD.encode(&path_bytes);
        let rel_path = rel_name
            .os_path()
            .map_err(|error| format!("cannot represent untracked path '{path_string}': {error}"))?;
        let full_path = worktree.join(&rel_path);
        let meta = std::fs::symlink_metadata(&full_path).map_err(|error| {
            format!(
                "cannot inspect untracked entry '{}': {error}",
                crate::git::display_path(&full_path)
            )
        })?;
        untracked_names.push(path_string.clone());

        match classify_entry(&full_path, &meta)? {
            EntryKind::Symlink => {
                let target = std::fs::read_link(&full_path).map_err(|error| {
                    format!(
                        "cannot read untracked symlink '{}': {error}",
                        crate::git::display_path(&full_path)
                    )
                })?;
                let target_bytes = os_str_bytes(target.as_os_str());
                let target_name = GitName::from_bytes(&target_bytes);
                let target_string = match target_name.rule_text() {
                    Ok(text) => text.to_string(),
                    Err(_) => target_name.display().to_string(),
                };
                let target_bytes_base64 =
                    base64::engine::general_purpose::STANDARD.encode(&target_bytes);
                let target_sha256 = sha256_hex(&target_bytes);
                snapshot_untracked.push(UntrackedStateEntry::Symlink {
                    path_bytes,
                    target_bytes,
                    target_sha256: target_sha256.clone(),
                });
                captured_untracked.push(CapturedUntracked::Symlink(UntrackedRecord::Symlink {
                    path: path_string,
                    path_bytes_base64,
                    target: target_string,
                    target_bytes_base64,
                    target_sha256,
                }));
            }
            EntryKind::RegularFile => {
                let bytes = std::fs::read(&full_path).map_err(|error| {
                    format!(
                        "cannot read untracked file '{}': {error}",
                        crate::git::display_path(&full_path)
                    )
                })?;
                file_seq += 1;
                let bundle_file = format!("untracked/{file_seq:06}.bin");
                let mode = file_mode(&meta);
                let unix_mode = exact_unix_mode(&meta);
                let sha256 = sha256_hex(&bytes);
                let byte_len = bytes.len();
                snapshot_untracked.push(UntrackedStateEntry::File {
                    path_bytes,
                    mode,
                    unix_mode,
                    sha256: sha256.clone(),
                    bytes: byte_len,
                });
                captured_untracked.push(CapturedUntracked::File(CapturedUntrackedFile {
                    record: UntrackedRecord::File {
                        path: path_string,
                        path_bytes_base64,
                        bundle_file: bundle_file.clone(),
                        mode: mode.to_string(),
                        unix_mode,
                        sha256,
                        bytes: byte_len,
                    },
                    bundle_file,
                    bytes,
                }));
            }
            EntryKind::Directory => {
                return Err(format!(
                    "refusing to clean worktree '{}': untracked entry '{}' is an unsupported directory or nested repository",
                    crate::git::display_path(worktree),
                    crate::git::display_path(&full_path)
                ));
            }
            EntryKind::Unsupported(kind) => {
                return Err(format!(
                    "refusing to clean worktree '{}': untracked entry '{}' is an unsupported {kind}",
                    crate::git::display_path(worktree),
                    crate::git::display_path(&full_path)
                ));
            }
        }
    }

    let lost_marks = check_unsaved_attributes(worktree, &untracked_paths)?;
    let untracked_set: BTreeSet<&[u8]> = untracked_paths.iter().map(GitName::bytes).collect();
    verify_patches_restore(worktree, &staged_diff, &unstaged_diff, &untracked_set)?;
    let tracked_paths: Vec<Vec<u8>> = changed_tracked_paths(worktree)?.into_iter().collect();
    let mut tracked = Vec::new();
    for path_bytes in &tracked_paths {
        if let Some(entry) = raw_state(worktree, path_bytes)? {
            tracked.push(entry);
        }
    }

    let snapshot = WorktreeStateSnapshot {
        status_porcelain_sha256: sha256_hex(&status_porcelain),
        staged_diff_sha256: (!staged_diff.is_empty()).then(|| sha256_hex(&staged_diff)),
        unstaged_diff_sha256: (!unstaged_diff.is_empty()).then(|| sha256_hex(&unstaged_diff)),
        untracked: snapshot_untracked,
        tracked,
        tracked_paths,
    };

    Ok(CapturedWorktreePayload {
        staged_diff,
        unstaged_diff,
        untracked_names,
        captured_untracked,
        snapshot,
        lost_marks,
    })
}

/// Returns the system marks the files carry now.
fn verify_worktree_matches_snapshot(
    worktree: &Path,
    expected: &WorktreeStateSnapshot,
) -> Result<Vec<LostMarks>, String> {
    scan_worktree_for_unsupported_entries(worktree)?;
    let live = capture_worktree_payload(worktree)?;
    if live.snapshot != *expected {
        return Err(format!(
            "refusing to clean worktree '{}': working tree changed after recovery bundle was captured; rerun `codeflow work release` to capture the new edits",
            crate::git::display_path(worktree)
        ));
    }
    Ok(live.lost_marks)
}

/// The changed tracked paths: the working tree or the index against HEAD.
fn changed_tracked_paths(worktree: &Path) -> Result<BTreeSet<Vec<u8>>, String> {
    let mut changed = BTreeSet::new();
    for cached in [false, true] {
        let mut args = vec!["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff"];
        if cached {
            args.push("--cached");
        }
        args.push("HEAD");
        for name in run_neutral_str(worktree, None, &args)?
            .split(|byte| *byte == 0)
            .filter(|slice| !slice.is_empty())
        {
            changed.insert(name.to_vec());
        }
    }
    Ok(changed)
}

/// The raw state of a path on disk: a file's bytes or a link's target.
/// `None` when nothing or a folder is there.
fn raw_state(worktree: &Path, path_bytes: &[u8]) -> Result<Option<UntrackedStateEntry>, String> {
    let name = GitName::from_bytes(path_bytes);
    let rel = name
        .os_path()
        .map_err(|error| format!("cannot represent path '{}': {error}", name.display()))?;
    let full = worktree.join(rel);
    let meta = match std::fs::symlink_metadata(&full) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect '{}': {error}", name.display())),
    };
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&full)
            .map_err(|error| format!("cannot read link '{}': {error}", name.display()))?;
        let target_bytes = os_str_bytes(target.as_os_str());
        return Ok(Some(UntrackedStateEntry::Symlink {
            path_bytes: path_bytes.to_vec(),
            target_sha256: sha256_hex(&target_bytes),
            target_bytes,
        }));
    }
    if !meta.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&full)
        .map_err(|error| format!("cannot read '{}': {error}", name.display()))?;
    Ok(Some(UntrackedStateEntry::File {
        path_bytes: path_bytes.to_vec(),
        mode: file_mode(&meta),
        unix_mode: exact_unix_mode(&meta),
        sha256: sha256_hex(&bytes),
        bytes: bytes.len(),
    }))
}

fn entry_path(entry: &UntrackedStateEntry) -> &[u8] {
    match entry {
        UntrackedStateEntry::File { path_bytes, .. }
        | UntrackedStateEntry::Symlink { path_bytes, .. } => path_bytes,
    }
}

/// Whether the copy at `path` still holds what the snapshot recorded: the
/// same bytes for a file, the same target for a link.
fn still_as_saved(path: &Path, saved: &UntrackedStateEntry) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    match saved {
        UntrackedStateEntry::File { sha256, bytes, .. } => {
            meta.is_file()
                && std::fs::read(path)
                    .is_ok_and(|now| now.len() == *bytes && sha256_hex(&now) == *sha256)
        }
        UntrackedStateEntry::Symlink { target_bytes, .. } => {
            meta.file_type().is_symlink()
                && std::fs::read_link(path)
                    .is_ok_and(|now| os_str_bytes(now.as_os_str()) == *target_bytes)
        }
    }
}

/// The files moved out of a worktree before its reset.
struct MovedAside {
    /// The folder beside the recovery bundle that holds the moved copies.
    dir: PathBuf,
    /// Each moved path (as Git names it) and where its copy is.
    moved: Vec<(Vec<u8>, PathBuf)>,
    /// Copies that differ from the snapshot: someone saved again after the
    /// check. They are named; every copy stays in `dir` in any case.
    kept: Vec<String>,
    /// The name list in `dir`: for each numbered copy its original path.
    list: PathBuf,
}

/// The name of the numbered copy at position `at` of the name list.
fn copy_name(at: usize) -> String {
    format!("{:06}", at + 1)
}

/// Move every file the reset would rewrite (changed tracked files) and
/// every untracked file the bundle saved out of `worktree`, by rename into
/// `dir`, before anything is reset. A rename takes the file whole, also
/// when an editor saves it again a moment later, so the reset can never
/// write over new bytes and no removal by name follows. Then compare each
/// copy with the snapshot: a copy that differs stays in `dir` and is named.
///
/// # Errors
///
/// Moves everything back and stops when a folder on the way is no longer
/// a folder or a rename fails (for example when `dir` is on another file
/// system); nothing is reset then.
fn move_aside(
    worktree: &Path,
    snapshot: &WorktreeStateSnapshot,
    dir: &Path,
) -> Result<MovedAside, String> {
    let shown = crate::git::display_path(worktree);
    let mut expected: BTreeMap<&[u8], &UntrackedStateEntry> = BTreeMap::new();
    for entry in snapshot.tracked.iter().chain(&snapshot.untracked) {
        expected.insert(entry_path(entry), entry);
    }
    let mut aside = MovedAside {
        dir: dir.to_path_buf(),
        moved: Vec::new(),
        kept: Vec::new(),
        list: dir.join("moved-files.json"),
    };
    if expected.is_empty() {
        return Ok(aside);
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(|error| {
        format!(
            "cannot make the folder for moved files '{}': {error}",
            crate::git::display_path(dir)
        )
    })?;
    // The name list goes first, so every numbered copy can be traced to its
    // path whatever fails later. It stays with the copies.
    write_moved_file_list(&aside.list, expected.keys().copied())?;
    let list_shown = crate::git::display_path(&aside.list);
    for (at, path) in expected.keys().enumerate() {
        let name = GitName::from_bytes(path);
        let fail = |aside: &MovedAside, why: String| {
            let not_back = move_back(worktree, aside);
            format!(
                "refusing to reset worktree '{shown}': {why}; nothing was reset and the moved \
                 files are back in place{}. The list of moved copies is {list_shown}",
                if not_back.is_empty() {
                    String::new()
                } else {
                    format!(" except {}", not_back.join(", "))
                }
            )
        };
        let rel = match name.os_path() {
            Ok(rel) => rel,
            Err(error) => {
                return Err(fail(
                    &aside,
                    format!("cannot represent '{}': {error}", name.display()),
                ))
            }
        };
        let components: Vec<_> = rel.components().collect();
        let mut on_the_way = PathBuf::new();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            on_the_way.push(component);
            let is_folder = std::fs::symlink_metadata(worktree.join(&on_the_way))
                .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink());
            if !is_folder {
                return Err(fail(
                    &aside,
                    format!(
                        "'{}' is no longer a folder",
                        crate::git::display_path(&on_the_way)
                    ),
                ));
            }
        }
        let copy = dir.join(copy_name(at));
        match std::fs::rename(worktree.join(&rel), &copy) {
            Ok(()) => aside.moved.push((path.to_vec(), copy)),
            // Removed since the check: there is nothing to keep.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(fail(
                    &aside,
                    format!("cannot move '{}' aside ({error})", name.display()),
                ))
            }
        }
    }
    for (path, copy) in &aside.moved {
        let saved = expected[path.as_slice()];
        if !still_as_saved(copy, saved) {
            aside.kept.push(format!(
                "{} (saved again after the check; its new content is kept at {})",
                GitName::from_bytes(path).display(),
                crate::git::display_path(copy)
            ));
        }
    }
    Ok(aside)
}

fn write_moved_file_list<'a>(
    list_path: &Path,
    paths: impl Iterator<Item = &'a [u8]>,
) -> Result<(), String> {
    let list: Vec<serde_json::Value> = paths
        .enumerate()
        .map(|(at, path)| {
            serde_json::json!({
                "copy": copy_name(at),
                "path": GitName::from_bytes(path).display().to_string(),
                "path_bytes_base64": base64::engine::general_purpose::STANDARD.encode(path),
            })
        })
        .collect();
    let list_text = serde_json::to_vec_pretty(&list)
        .map_err(|error| format!("cannot write the list of moved files: {error}"))?;
    write_private(list_path, &list_text)
}

/// Give `from` the second name `to` without ever replacing `to`: a hard link
/// fails when `to` exists. A link is linked as itself, not its target. The
/// recovery copy keeps its name: this command never unlinks one.
fn link_back(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::hard_link(from, to)
}

/// Put each moved copy back where its path is still free, never over a
/// file that appeared there, and keep the copy in the recovery folder,
/// named in the list. Returns the paths that could not go back; on a
/// collision both the new file and the copy stay, and both are named.
fn move_back(worktree: &Path, aside: &MovedAside) -> Vec<String> {
    let mut not_back = Vec::new();
    for (path, copy) in &aside.moved {
        let name = GitName::from_bytes(path);
        let copy_shown = crate::git::display_path(copy);
        let Ok(rel) = name.os_path() else {
            not_back.push(format!("{} (its copy is at {copy_shown})", name.display()));
            continue;
        };
        match link_back(copy, &worktree.join(rel)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                not_back.push(format!(
                    "{} (a new file is there and was kept; the moved copy is at {copy_shown})",
                    name.display()
                ));
            }
            Err(error) => not_back.push(format!(
                "{} ({error}; its copy is at {copy_shown})",
                name.display()
            )),
        }
    }
    not_back
}

/// The last look right before the reset, over every path the reset writes:
/// each path that differs from HEAD now. One the check did not see (a clean
/// file someone saved while others were moved) stops the reset. A moved or
/// changed path must still be empty (or an empty folder), and every folder
/// on its way a real folder.
fn ensure_paths_still_empty(
    worktree: &Path,
    snapshot: &WorktreeStateSnapshot,
    aside: &MovedAside,
) -> Result<(), String> {
    let mut paths: BTreeSet<&[u8]> = snapshot.tracked_paths.iter().map(Vec::as_slice).collect();
    paths.extend(aside.moved.iter().map(|(path, _)| path.as_slice()));
    let mut occupied = Vec::new();
    match changed_tracked_paths(worktree) {
        Ok(now) => {
            let mut named = BTreeSet::new();
            for path in &now {
                if paths.contains(path.as_slice()) {
                    continue;
                }
                let name = GitName::from_bytes(path);
                // A replaced folder on the way is named itself, once, rather
                // than each untouched file below it.
                let what = match name.os_path() {
                    Ok(rel) => match folders_on_the_way(worktree, &rel) {
                        Err(folder) => folder,
                        Ok(_) => format!("{} (changed since the check)", name.display()),
                    },
                    Err(_) => name.display().to_string(),
                };
                if named.insert(what.clone()) {
                    occupied.push(what);
                }
            }
        }
        Err(error) => occupied.push(format!("the paths the reset writes ({error})")),
    }
    for path in paths {
        if let Some(what) = place_in_the_way(worktree, path) {
            occupied.push(what);
        }
    }
    if occupied.is_empty() {
        return Ok(());
    }
    let not_back = move_back(worktree, aside);
    Err(format!(
        "refusing to reset worktree '{}': {} appeared after the files were moved aside, and \
         the reset would write over it; nothing was reset{}. Rerun `codeflow work release` \
         once the file is saved",
        crate::git::display_path(worktree),
        occupied.join(", "),
        if not_back.is_empty() {
            String::new()
        } else {
            format!(
                "; not moved back: {}. The list of moved copies is {}",
                not_back.join(", "),
                crate::git::display_path(&aside.list)
            )
        }
    ))
}

/// The folders on the way to `rel`: `Ok(true)` when each is a real folder,
/// `Ok(false)` when one is missing, and `Err` naming the first that is a file
/// or link, or that cannot be read.
fn folders_on_the_way(worktree: &Path, rel: &Path) -> Result<bool, String> {
    let components: Vec<_> = rel.components().collect();
    let mut dir = PathBuf::new();
    for component in components.iter().take(components.len().saturating_sub(1)) {
        dir.push(component);
        match std::fs::symlink_metadata(worktree.join(&dir)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(format!(
                    "{} (a file or link where a folder belongs)",
                    crate::git::display_path(&dir)
                ))
            }
            Err(_) => return Err(crate::git::display_path(&dir)),
        }
    }
    Ok(true)
}

/// What is in the way of the reset writing `path`, or `None` when its place
/// is free: nothing there, or an empty folder. A file or link where a folder
/// on the way belongs is in the way (`lstat` then fails with ENOTDIR, which
/// is not absence), and so is any place that cannot be read.
fn place_in_the_way(worktree: &Path, path: &[u8]) -> Option<String> {
    let name = GitName::from_bytes(path);
    let Ok(rel) = name.os_path() else {
        return Some(name.display().to_string());
    };
    match folders_on_the_way(worktree, &rel) {
        Err(what) => return Some(what),
        // Nothing below a missing folder either.
        Ok(false) => return None,
        Ok(true) => {}
    }
    let full = worktree.join(&rel);
    match std::fs::symlink_metadata(&full) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            let empty = std::fs::read_dir(&full).is_ok_and(|mut entries| entries.next().is_none());
            (!empty).then(|| name.display().to_string())
        }
        _ => Some(name.display().to_string()),
    }
}

/// After the reset: remove folders the moves left empty, and name what
/// stays: the folder of moved copies with its name list, copies saved again
/// after the check, and untracked entries the bundle left out. No moved copy
/// is deleted, because an editor that holds one open can still write into
/// it; the clean-up of old recovery folders removes them later. Never
/// removes a file in the worktree, so nothing the reset wrote is touched.
fn finish_after_reset(worktree: &Path, aside: &MovedAside) -> Result<Vec<String>, String> {
    let mut parents = BTreeSet::new();
    for (path, _) in &aside.moved {
        if let Ok(rel) = GitName::from_bytes(path).os_path() {
            let mut dir = rel.parent();
            while let Some(parent) = dir.filter(|parent| !parent.as_os_str().is_empty()) {
                parents.insert(parent.to_path_buf());
                dir = parent.parent();
            }
        }
    }
    let mut parents: Vec<PathBuf> = parents.into_iter().collect();
    parents.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    for dir in parents {
        // Removes only a folder that is empty.
        let _ = std::fs::remove_dir(worktree.join(dir));
    }
    let left = git_bytes(
        worktree,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )?;
    let mut named = Vec::new();
    if !aside.moved.is_empty() {
        named.push(format!(
            "the files moved aside before the reset are kept in {} (list: {})",
            crate::git::display_path(&aside.dir),
            crate::git::display_path(&aside.list)
        ));
    }
    named.extend(aside.kept.iter().cloned());
    named.extend(
        left.split(|byte| *byte == 0)
            .filter(|slice| !slice.is_empty())
            .map(|slice| GitName::from_bytes(slice).display().to_string()),
    );
    Ok(named)
}

fn verify_worktree_still_clean(worktree: &Path) -> Result<(), String> {
    scan_worktree_for_unsupported_entries(worktree)?;
    let unmerged = git_bytes(worktree, &["ls-files", "--unmerged", "-z"])?;
    if !unmerged.is_empty() {
        return Err(format!(
            "refusing to detach worktree '{}': unresolved merge conflicts appeared after inspection",
            crate::git::display_path(worktree)
        ));
    }
    let status = git_bytes(
        worktree,
        &["status", "--porcelain=v1", "--untracked-files=all", "-z"],
    )?;
    if !status.is_empty() {
        return Err(format!(
            "refusing to detach worktree '{}': uncommitted changes appeared after inspection",
            crate::git::display_path(worktree)
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn capture_and_verify_recovery_bundle(
    recovery_tree: &Tree,
    task_id: &str,
    branch: &str,
    claim_commit: Oid,
    work: &WorktreeWork,
) -> Result<(RecoveryBundle, WorktreeStateSnapshot), String> {
    let payload = capture_worktree_payload(&work.path)?;
    let now = SystemTime::now();
    let created = super::rfc3339_at(now);
    let compact_ts = compact_utc_timestamp(now);
    let bundle_rel = pick_noclobber_bundle_rel(recovery_tree, task_id, &compact_ts)?;

    let mut artifacts = Vec::new();
    let mut staged_record = None;
    let mut staged_path_out = None;
    if !payload.staged_diff.is_empty() {
        let expected_sha = sha256_hex(&payload.staged_diff);
        let rel = format!("{bundle_rel}/staged.patch");
        let target = write_and_verify_contained_file(
            recovery_tree,
            &rel,
            &payload.staged_diff,
            &expected_sha,
            true,
        )?;
        staged_record = Some(PatchRecord {
            file: "staged.patch".to_string(),
            sha256: expected_sha.clone(),
            bytes: payload.staged_diff.len(),
        });
        artifacts.push(RecoveryArtifact {
            kind: "staged_patch".to_string(),
            path: target.clone(),
            sha256: expected_sha,
            bytes: payload.staged_diff.len(),
        });
        staged_path_out = Some(target);
    }

    let mut unstaged_record = None;
    let mut unstaged_path_out = None;
    if !payload.unstaged_diff.is_empty() {
        let expected_sha = sha256_hex(&payload.unstaged_diff);
        let rel = format!("{bundle_rel}/unstaged.patch");
        let target = write_and_verify_contained_file(
            recovery_tree,
            &rel,
            &payload.unstaged_diff,
            &expected_sha,
            true,
        )?;
        unstaged_record = Some(PatchRecord {
            file: "unstaged.patch".to_string(),
            sha256: expected_sha.clone(),
            bytes: payload.unstaged_diff.len(),
        });
        artifacts.push(RecoveryArtifact {
            kind: "unstaged_patch".to_string(),
            path: target.clone(),
            sha256: expected_sha,
            bytes: payload.unstaged_diff.len(),
        });
        unstaged_path_out = Some(target);
    }

    let mut untracked_records = Vec::with_capacity(payload.captured_untracked.len());
    for entry in payload.captured_untracked {
        match entry {
            CapturedUntracked::File(file) => {
                let expected_sha = sha256_hex(&file.bytes);
                let rel = format!("{bundle_rel}/{}", file.bundle_file);
                let target = write_and_verify_contained_file(
                    recovery_tree,
                    &rel,
                    &file.bytes,
                    &expected_sha,
                    false,
                )?;
                artifacts.push(RecoveryArtifact {
                    kind: "untracked_file".to_string(),
                    path: target,
                    sha256: expected_sha,
                    bytes: file.bytes.len(),
                });
                untracked_records.push(file.record);
            }
            CapturedUntracked::Symlink(record) => {
                untracked_records.push(record);
            }
        }
    }

    let manifest = RecoveryManifest {
        version: RECOVERY_MANIFEST_VERSION,
        task_id: task_id.to_string(),
        branch: branch.to_string(),
        commit: claim_commit.to_string(),
        worktree: crate::git::display_path(&work.path),
        created,
        status: work.uncommitted.clone(),
        staged_patch: staged_record,
        unstaged_patch: unstaged_record,
        untracked: untracked_records,
    };
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("cannot serialize recovery manifest: {error}"))?;
    manifest_bytes.push(b'\n');
    let expected_manifest_sha = sha256_hex(&manifest_bytes);
    let manifest_rel = format!("{bundle_rel}/manifest.json");
    let manifest_path = write_and_verify_contained_file(
        recovery_tree,
        &manifest_rel,
        &manifest_bytes,
        &expected_manifest_sha,
        true,
    )?;

    let bundle_dir =
        std::fs::canonicalize(recovery_tree.path().join(&bundle_rel)).map_err(|error| {
            format!(
                "cannot canonicalize recovery bundle directory '{}': {error}",
                crate::git::display_path(&recovery_tree.path().join(&bundle_rel))
            )
        })?;
    if !bundle_dir.starts_with(recovery_tree.path()) || bundle_dir == recovery_tree.path() {
        return Err(format!(
            "recovery bundle directory '{}' escapes repository common directory '{}'",
            crate::git::display_path(&bundle_dir),
            crate::git::display_path(recovery_tree.path())
        ));
    }

    // Re-read and parse manifest.json through the confined tree and re-verify
    // every artifact digest referenced by it before allowing any cleanup.
    let reread_limit = u64::try_from(manifest_bytes.len())
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let reread_manifest_bytes =
        recovery_tree
            .read(&manifest_rel, reread_limit)
            .map_err(|error| {
                format!(
                    "failed to re-read recovery manifest '{}': {error}",
                    crate::git::display_path(&manifest_path)
                )
            })?;
    let reread_manifest_sha = sha256_hex(&reread_manifest_bytes);
    if reread_manifest_sha != expected_manifest_sha {
        return Err(format!(
            "recovery manifest '{}' digest mismatch ({reread_manifest_sha} != {expected_manifest_sha}); refusing cleanup",
            crate::git::display_path(&manifest_path)
        ));
    }
    let parsed_manifest: RecoveryManifest = serde_json::from_slice(&reread_manifest_bytes)
        .map_err(|error| {
            format!(
                "recovery manifest '{}' failed JSON verification: {error}",
                crate::git::display_path(&manifest_path)
            )
        })?;
    verify_manifest_artifacts_in_tree(recovery_tree, Some(&bundle_rel), &parsed_manifest)?;

    Ok((
        RecoveryBundle {
            worktree: work.path.clone(),
            dir: crate::portable_path::without_verbatim(bundle_dir),
            manifest_path: crate::portable_path::without_verbatim(manifest_path),
            manifest_sha256: reread_manifest_sha,
            staged_patch: staged_path_out.map(crate::portable_path::without_verbatim),
            unstaged_patch: unstaged_path_out.map(crate::portable_path::without_verbatim),
            untracked_files: payload.untracked_names,
            artifacts,
            lost_marks: payload.lost_marks,
        },
        payload.snapshot,
    ))
}

fn bundle_artifact_rel(bundle_rel: Option<&str>, file: &str) -> String {
    match bundle_rel {
        Some(prefix) => format!("{prefix}/{file}"),
        None => file.to_string(),
    }
}

fn verify_manifest_artifacts_in_tree(
    recovery_tree: &Tree,
    bundle_rel: Option<&str>,
    manifest: &RecoveryManifest,
) -> Result<(), String> {
    if let Some(ref staged) = manifest.staged_patch {
        let rel = bundle_artifact_rel(bundle_rel, &staged.file);
        verify_contained_file(recovery_tree, &rel, &staged.sha256, staged.bytes, true)?;
    }
    if let Some(ref unstaged) = manifest.unstaged_patch {
        let rel = bundle_artifact_rel(bundle_rel, &unstaged.file);
        verify_contained_file(recovery_tree, &rel, &unstaged.sha256, unstaged.bytes, true)?;
    }
    for entry in &manifest.untracked {
        if let UntrackedRecord::File {
            bundle_file,
            sha256,
            bytes,
            ..
        } = entry
        {
            let rel = bundle_artifact_rel(bundle_rel, bundle_file);
            verify_contained_file(recovery_tree, &rel, sha256, *bytes, false)?;
        }
    }
    Ok(())
}

fn write_and_verify_contained_file(
    recovery_tree: &Tree,
    relative: &str,
    bytes: &[u8],
    expected_sha: &str,
    require_non_empty: bool,
) -> Result<PathBuf, String> {
    // Store every recovery artifact with restricted 0600 permissions on Unix
    // before writing any bytes so copying private files into the recovery
    // bundle never widens their permissions on disk.
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt as _;
        Some(std::fs::Permissions::from_mode(0o600))
    };
    #[cfg(not(unix))]
    let permissions: Option<std::fs::Permissions> = None;

    recovery_tree
        .create_new_keeping(relative, bytes, permissions.as_ref())
        .map_err(|error| {
            format!(
                "cannot persist recovery artifact '{}': {error}",
                crate::git::display_path(&recovery_tree.path().join(relative))
            )
        })?;

    verify_contained_file(
        recovery_tree,
        relative,
        expected_sha,
        bytes.len(),
        require_non_empty,
    )?;

    let full = recovery_tree.path().join(relative);
    let canon = std::fs::canonicalize(&full).map_err(|error| {
        format!(
            "cannot canonicalize recovery artifact '{}': {error}",
            crate::git::display_path(&full)
        )
    })?;
    if !canon.starts_with(recovery_tree.path()) {
        return Err(format!(
            "recovery artifact '{}' escapes repository common directory '{}'",
            crate::git::display_path(&canon),
            crate::git::display_path(recovery_tree.path())
        ));
    }
    Ok(canon)
}

fn verify_contained_file(
    recovery_tree: &Tree,
    relative: &str,
    expected_sha: &str,
    expected_bytes: usize,
    require_non_empty: bool,
) -> Result<(), String> {
    let limit = u64::try_from(expected_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let persisted = recovery_tree.read(relative, limit).map_err(|error| {
        format!(
            "failed to verify recovery artifact '{}': {error}",
            crate::git::display_path(&recovery_tree.path().join(relative))
        )
    })?;
    if require_non_empty && persisted.is_empty() {
        return Err(format!(
            "recovery artifact '{}' was written empty; refusing cleanup",
            crate::git::display_path(&recovery_tree.path().join(relative))
        ));
    }
    if persisted.len() != expected_bytes {
        return Err(format!(
            "recovery artifact '{}' size mismatch ({} != {expected_bytes}); refusing cleanup",
            crate::git::display_path(&recovery_tree.path().join(relative)),
            persisted.len()
        ));
    }
    let persisted_sha = sha256_hex(&persisted);
    if persisted_sha != expected_sha {
        return Err(format!(
            "recovery artifact '{}' digest mismatch ({persisted_sha} != {expected_sha}); refusing cleanup",
            crate::git::display_path(&recovery_tree.path().join(relative))
        ));
    }
    Ok(())
}

enum PreparedUntrackedRestore {
    File {
        rel_path: PathBuf,
        bytes: Vec<u8>,
        permissions: Option<std::fs::Permissions>,
    },
    Symlink {
        rel_path: PathBuf,
        target: OsString,
    },
}

fn restored_file_permissions(
    mode: &str,
    unix_mode: Option<u32>,
) -> Result<Option<std::fs::Permissions>, String> {
    if let Some(bits) = unix_mode {
        if bits > 0o7777 {
            return Err(format!("invalid unix_mode {bits:#o} in recovery manifest"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let perm = unix_mode.unwrap_or(if mode == "100755" { 0o755 } else { 0o644 });
        Ok(Some(std::fs::Permissions::from_mode(perm)))
    }
    #[cfg(not(unix))]
    {
        let _ = (mode, unix_mode);
        Ok(None)
    }
}

/// Restore a verified recovery bundle into `worktree`, preserving staged
/// index state, unstaged working-tree edits, untracked regular files (with
/// exact Unix permission bits), and untracked symlinks.
///
/// Anchors both `bundle_dir` and `worktree` through descriptor-relative
/// no-follow `Tree` handles, refuses any symlinked or existing destination
/// conflict and checks patch applicability before mutating `worktree`.
///
/// # Errors
///
/// Refuses missing or corrupt manifests, SHA-256 mismatches, path-traversal or
/// `.git` entries, symlinked or existing destination conflicts, patch
/// applicability failures, or failed Git/filesystem writes.
#[allow(clippy::too_many_lines)]
pub fn restore_recovery_bundle(bundle_dir: &Path, worktree: &Path) -> Result<(), String> {
    let bundle_tree = Tree::open(bundle_dir).map_err(|error| {
        format!(
            "cannot open recovery bundle '{}': {error}",
            crate::git::display_path(bundle_dir)
        )
    })?;
    let manifest_meta = bundle_tree.metadata("manifest.json").map_err(|error| {
        format!(
            "cannot inspect recovery manifest '{}': {error}",
            crate::git::display_path(&bundle_tree.path().join("manifest.json"))
        )
    })?;
    let manifest_limit = manifest_meta.len().saturating_add(1);
    let manifest_bytes = bundle_tree
        .read("manifest.json", manifest_limit)
        .map_err(|error| {
            format!(
                "cannot read recovery manifest '{}': {error}",
                crate::git::display_path(&bundle_tree.path().join("manifest.json"))
            )
        })?;
    let manifest: RecoveryManifest = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        format!(
            "cannot parse recovery manifest '{}': {error}",
            crate::git::display_path(&bundle_tree.path().join("manifest.json"))
        )
    })?;
    if manifest.version != RECOVERY_MANIFEST_VERSION {
        return Err(format!(
            "unsupported recovery manifest version {}",
            manifest.version
        ));
    }
    verify_manifest_artifacts_in_tree(&bundle_tree, None, &manifest)?;

    let worktree_tree = Tree::open(worktree).map_err(|error| {
        format!(
            "cannot open destination worktree '{}': {error}",
            crate::git::display_path(worktree)
        )
    })?;

    let staged_patch_path = manifest
        .staged_patch
        .as_ref()
        .map(|patch| crate::portable_path::without_verbatim(bundle_tree.path().join(&patch.file)));
    let unstaged_patch_path = manifest
        .unstaged_patch
        .as_ref()
        .map(|patch| crate::portable_path::without_verbatim(bundle_tree.path().join(&patch.file)));
    // A new file can sit where a staged deletion removes a tracked one; the
    // patches remove that tracked file before the new one is written.
    let removed_by_patches = paths_removed_by_patches(
        worktree_tree.path(),
        &[staged_patch_path.as_deref(), unstaged_patch_path.as_deref()],
    )?;
    let must_be_absent =
        |rel_path: &Path| !removed_by_patches.contains(&os_str_bytes(rel_path.as_os_str()));

    // Pre-validate every untracked entry and verify no destination path or
    // parent component is a symlink or already exists BEFORE mutating anything.
    let mut seen_paths = BTreeSet::new();
    let mut prepared_untracked = Vec::with_capacity(manifest.untracked.len());
    for entry in &manifest.untracked {
        match entry {
            UntrackedRecord::File {
                path_bytes_base64,
                bundle_file,
                mode,
                unix_mode,
                sha256,
                bytes: expected_len,
                ..
            } => {
                let rel_path = decode_safe_relative_path(path_bytes_base64)?;
                record_unique_restore_path(&mut seen_paths, &rel_path)?;
                if must_be_absent(&rel_path) {
                    worktree_tree
                        .ensure_absent_path(&rel_path)
                        .map_err(|error| {
                            format!(
                                "refusing to restore '{}': {error}",
                                crate::git::display_path(&worktree_tree.path().join(&rel_path))
                            )
                        })?;
                }
                let permissions = restored_file_permissions(mode, *unix_mode)?;
                let limit = u64::try_from(*expected_len)
                    .unwrap_or(u64::MAX)
                    .saturating_add(1);
                let blob_bytes = bundle_tree.read(bundle_file, limit).map_err(|error| {
                    format!(
                        "cannot read recovery file '{}': {error}",
                        crate::git::display_path(&bundle_tree.path().join(bundle_file))
                    )
                })?;
                if blob_bytes.len() != *expected_len || sha256_hex(&blob_bytes) != *sha256 {
                    return Err(format!(
                        "recovery file '{}' failed integrity check",
                        crate::git::display_path(&bundle_tree.path().join(bundle_file))
                    ));
                }
                prepared_untracked.push(PreparedUntrackedRestore::File {
                    rel_path,
                    bytes: blob_bytes,
                    permissions,
                });
            }
            UntrackedRecord::Symlink {
                path_bytes_base64,
                target_bytes_base64,
                target_sha256,
                ..
            } => {
                let rel_path = decode_safe_relative_path(path_bytes_base64)?;
                record_unique_restore_path(&mut seen_paths, &rel_path)?;
                if must_be_absent(&rel_path) {
                    worktree_tree
                        .ensure_absent_path(&rel_path)
                        .map_err(|error| {
                            format!(
                                "refusing to restore symlink '{}': {error}",
                                crate::git::display_path(&worktree_tree.path().join(&rel_path))
                            )
                        })?;
                }
                let target_bytes = base64::engine::general_purpose::STANDARD
                    .decode(target_bytes_base64)
                    .map_err(|error| format!("invalid symlink target base64: {error}"))?;
                if sha256_hex(&target_bytes) != *target_sha256 {
                    return Err("recovery symlink target failed integrity check".to_string());
                }
                let target_os = os_string_from_bytes(&target_bytes)?;
                prepared_untracked.push(PreparedUntrackedRestore::Symlink {
                    rel_path,
                    target: target_os,
                });
            }
        }
    }

    // Pre-check patch applicability before mutating the worktree.
    if let Some(ref staged_path) = staged_patch_path {
        git_os(
            worktree_tree.path(),
            &[
                OsStr::new("apply"),
                OsStr::new("--check"),
                OsStr::new("--index"),
                staged_path.as_os_str(),
            ],
        )?;
    } else if let Some(ref unstaged_path) = unstaged_patch_path {
        git_os(
            worktree_tree.path(),
            &[
                OsStr::new("apply"),
                OsStr::new("--check"),
                unstaged_path.as_os_str(),
            ],
        )?;
    }

    if let Some(ref staged_path) = staged_patch_path {
        git_os(
            worktree_tree.path(),
            &[
                OsStr::new("apply"),
                OsStr::new("--index"),
                staged_path.as_os_str(),
            ],
        )?;
    }
    if let Some(ref unstaged_path) = unstaged_patch_path {
        if let Some(ref staged_path) = staged_patch_path {
            if let Err(error) = git_os(
                worktree_tree.path(),
                &[
                    OsStr::new("apply"),
                    OsStr::new("--check"),
                    unstaged_path.as_os_str(),
                ],
            ) {
                let _ = git_os(
                    worktree_tree.path(),
                    &[
                        OsStr::new("apply"),
                        OsStr::new("--reverse"),
                        OsStr::new("--index"),
                        staged_path.as_os_str(),
                    ],
                );
                return Err(error);
            }
        }
        git_os(
            worktree_tree.path(),
            &[OsStr::new("apply"), unstaged_path.as_os_str()],
        )?;
    }

    // Write every untracked entry strictly through the confined no-follow
    // worktree handle so an existing or racing symlink can never escape.
    for item in prepared_untracked {
        match item {
            PreparedUntrackedRestore::File {
                rel_path,
                bytes,
                permissions,
            } => {
                worktree_tree
                    .create_new_path_keeping(&rel_path, &bytes, permissions.as_ref())
                    .map_err(|error| {
                        format!(
                            "cannot restore file '{}': {error}",
                            crate::git::display_path(&worktree_tree.path().join(&rel_path))
                        )
                    })?;
            }
            PreparedUntrackedRestore::Symlink { rel_path, target } => {
                worktree_tree
                    .create_symlink_new_path(&rel_path, &target)
                    .map_err(|error| {
                        format!(
                            "cannot restore symlink '{}': {error}",
                            crate::git::display_path(&worktree_tree.path().join(&rel_path))
                        )
                    })?;
            }
        }
    }
    Ok(())
}

fn record_unique_restore_path(seen: &mut BTreeSet<PathBuf>, rel_path: &Path) -> Result<(), String> {
    if seen.contains(rel_path) {
        return Err(format!(
            "duplicate destination path '{}' in recovery manifest",
            crate::git::display_path(rel_path)
        ));
    }
    for existing in seen.iter() {
        if rel_path.starts_with(existing) || existing.starts_with(rel_path) {
            return Err(format!(
                "conflicting destination paths '{}' and '{}' in recovery manifest",
                crate::git::display_path(existing),
                crate::git::display_path(rel_path)
            ));
        }
    }
    seen.insert(rel_path.to_path_buf());
    Ok(())
}

fn decode_safe_relative_path(encoded: &str) -> Result<PathBuf, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| format!("invalid recovery path base64: {error}"))?;
    let path = GitName::from_bytes(&raw)
        .os_path()
        .map_err(|error| format!("cannot decode recovery relative path: {error}"))?;
    if path.as_os_str().is_empty() {
        return Err("recovery entry has an empty relative path".to_string());
    }
    for comp in path.components() {
        let Component::Normal(name) = comp else {
            return Err(format!(
                "refusing unsafe relative path '{}' in recovery manifest",
                crate::git::display_path(&path)
            ));
        };
        if os_str_bytes(name).eq_ignore_ascii_case(b".git") {
            return Err(format!(
                "refusing reserved '.git' path '{}' in recovery manifest",
                crate::git::display_path(&path)
            ));
        }
    }
    Ok(path)
}

fn os_str_bytes(value: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        value.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        value.as_encoded_bytes().to_vec()
    }
}

#[allow(clippy::unnecessary_wraps)]
fn os_string_from_bytes(bytes: &[u8]) -> Result<OsString, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        Ok(OsStr::from_bytes(bytes).to_os_string())
    }
    #[cfg(not(unix))]
    {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| format!("non-UTF-8 symlink target on non-Unix host: {error}"))?;
        Ok(OsString::from(text))
    }
}

enum EntryKind {
    Symlink,
    RegularFile,
    Directory,
    Unsupported(&'static str),
}

#[allow(clippy::unnecessary_wraps)]
fn classify_entry(path: &Path, meta: &std::fs::Metadata) -> Result<EntryKind, String> {
    if meta.file_type().is_symlink() {
        return Ok(EntryKind::Symlink);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        const S_IFMT: u32 = 0o170_000;
        const S_IFREG: u32 = 0o100_000;
        const S_IFDIR: u32 = 0o040_000;
        const S_IFIFO: u32 = 0o010_000;
        const S_IFSOCK: u32 = 0o140_000;
        const S_IFBLK: u32 = 0o060_000;
        const S_IFCHR: u32 = 0o020_000;
        let _ = path;
        Ok(match meta.mode() & S_IFMT {
            S_IFREG => EntryKind::RegularFile,
            S_IFDIR => EntryKind::Directory,
            S_IFIFO => EntryKind::Unsupported("FIFO/named pipe"),
            S_IFSOCK => EntryKind::Unsupported("Unix socket"),
            S_IFBLK => EntryKind::Unsupported("block device"),
            S_IFCHR => EntryKind::Unsupported("character device"),
            _ => EntryKind::Unsupported("special file"),
        })
    }
    #[cfg(not(unix))]
    {
        match absence::is_kind(path, true) {
            Some(true) => Ok(EntryKind::Directory),
            Some(false) => match absence::is_kind(path, false) {
                Some(true) => Ok(EntryKind::RegularFile),
                Some(false) => Ok(EntryKind::Unsupported("special file")),
                None => Err(format!(
                    "cannot classify filesystem entry '{}'",
                    crate::git::display_path(path)
                )),
            },
            None => Err(format!(
                "cannot classify filesystem entry '{}'",
                crate::git::display_path(path)
            )),
        }
    }
}

fn file_mode(meta: &std::fs::Metadata) -> &'static str {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 != 0 {
            return "100755";
        }
    }
    let _ = meta;
    "100644"
}

#[allow(clippy::unnecessary_wraps)]
fn exact_unix_mode(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Some(meta.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let dir = crate::portable_path::without_verbatim(dir.to_path_buf());
    let out = history::command()
        .arg("-C")
        .arg(&dir)
        .args(args)
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let stderr = GitName::from_bytes(&out.stderr).display().to_string();
        let message = stderr.strip_suffix('\n').unwrap_or(&stderr);
        Err(crate::git::remote_query::display_urls(message))
    }
}

/// `git apply` at restore, with the same neutral settings the patches were
/// made and checked with.
fn git_os(dir: &Path, args: &[&OsStr]) -> Result<(), String> {
    run_neutral(dir, None, args).map(drop)
}

fn git(dir: &Path, args: &[&str]) -> Result<(), String> {
    git_bytes(dir, args).map(drop)
}

/// Settings of the person or the repository that change what `git diff`
/// writes or what `git apply` accepts. The recovery patches are made and
/// applied with these set to Git's defaults, so a prefix, colour or
/// whitespace rule never makes a patch that cannot be applied (loss list A6).
const NEUTRAL_CONFIG: [&str; 14] = [
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "diff.relative=false",
    "-c",
    "color.diff=false",
    "-c",
    "color.ui=false",
    "-c",
    "apply.whitespace=nowarn",
];

/// Options that make `git diff` write a plain patch Git can apply: no
/// external diff program, no text conversion (which can leave out the real
/// bytes), no colour, fixed prefixes and full object names for binary
/// content.
const PATCH_OPTIONS: [&str; 10] = [
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--no-renames",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--full-index",
    "--binary",
    "--submodule=short",
];

/// Attributes the system sets itself: macOS marks a file a tracked process
/// writes, a downloaded one and the day it was last opened; `SELinux` labels
/// every file. They do not stop a release, which names each file that loses one.
const SYSTEM_SET_ATTRIBUTES: [&str; 4] = [
    "com.apple.provenance",
    "com.apple.quarantine",
    "com.apple.lastuseddate#PS",
    "security.selinux",
];

/// A scratch index whose new objects go to a private object folder, with
/// the repository's own objects as its alternate. The check before the
/// reset writes the unsent edits as blobs; they stay in the scratch folder
/// and go with it, instead of entering the repository's object store.
struct ScratchIndex<'a> {
    index: &'a Path,
    objects: &'a Path,
    alternate: &'a Path,
}

fn run_neutral(
    dir: &Path,
    scratch: Option<&ScratchIndex<'_>>,
    args: &[&OsStr],
) -> Result<Vec<u8>, String> {
    let dir = crate::portable_path::without_verbatim(dir.to_path_buf());
    let mut command = history::command();
    command
        .arg("-C")
        .arg(&dir)
        .args(NEUTRAL_CONFIG)
        .args(args)
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_DIFF_OPTS");
    if let Some(scratch) = scratch {
        command
            .env("GIT_INDEX_FILE", scratch.index)
            .env("GIT_OBJECT_DIRECTORY", scratch.objects)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", scratch.alternate);
    }
    let out = command
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let stderr = GitName::from_bytes(&out.stderr).display().to_string();
        let message = stderr.strip_suffix('\n').unwrap_or(&stderr);
        Err(crate::git::remote_query::display_urls(message))
    }
}

fn run_neutral_str(
    dir: &Path,
    scratch: Option<&ScratchIndex<'_>>,
    args: &[&str],
) -> Result<Vec<u8>, String> {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    run_neutral(dir, scratch, &args)
}

/// An absolute path Git reports with `rev-parse --git-path`.
fn git_path(worktree: &Path, name: &str) -> Result<PathBuf, String> {
    let out = run_neutral_str(
        worktree,
        None,
        &["rev-parse", "--path-format=absolute", "--git-path", name],
    )?;
    GitName::from_bytes(out.strip_suffix(b"\n").unwrap_or(&out))
        .os_path()
        .map_err(|error| {
            format!(
                "cannot represent the {name} path of '{}': {error}",
                crate::git::display_path(worktree)
            )
        })
}

/// The staged (`cached`) or unstaged changes of `worktree` as a patch that
/// does not depend on anyone's Git settings.
fn neutral_patch(worktree: &Path, cached: bool) -> Result<Vec<u8>, String> {
    let mut args = vec!["diff"];
    if cached {
        args.push("--cached");
    }
    args.extend(PATCH_OPTIONS);
    run_neutral_str(worktree, None, &args)
}

fn tree_id(worktree: &Path, scratch: &ScratchIndex<'_>) -> Result<String, String> {
    let out = run_neutral_str(worktree, Some(scratch), &["write-tree"])?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// The tracked paths that applying `patches` (in order) to the current
/// index removes. Worked out on a copy of the index with a private object
/// folder, so nothing in the worktree or the repository changes.
fn paths_removed_by_patches(
    worktree: &Path,
    patches: &[Option<&Path>],
) -> Result<BTreeSet<Vec<u8>>, String> {
    let patches: Vec<&Path> = patches.iter().flatten().copied().collect();
    if patches.is_empty() {
        return Ok(BTreeSet::new());
    }
    let scratch = private_scratch()?;
    let objects = scratch.path().join("objects");
    std::fs::create_dir(&objects)
        .map_err(|error| format!("cannot make a scratch object folder: {error}"))?;
    let alternate = git_path(worktree, "objects")?;
    let copy = scratch.path().join("index");
    std::fs::copy(git_path(worktree, "index")?, &copy).map_err(|error| {
        format!(
            "cannot copy the index of '{}': {error}",
            crate::git::display_path(worktree)
        )
    })?;
    let index = ScratchIndex {
        index: &copy,
        objects: &objects,
        alternate: &alternate,
    };
    let paths = |index: &ScratchIndex<'_>| -> Result<BTreeSet<Vec<u8>>, String> {
        Ok(run_neutral_str(worktree, Some(index), &["ls-files", "-z"])?
            .split(|byte| *byte == 0)
            .filter(|slice| !slice.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    };
    let before = paths(&index)?;
    for patch in patches {
        // A patch that does not apply removes nothing here; the check of
        // each patch before the restore reports it.
        if run_neutral(
            worktree,
            Some(&index),
            &[
                OsStr::new("apply"),
                OsStr::new("--cached"),
                patch.as_os_str(),
            ],
        )
        .is_err()
        {
            return Ok(BTreeSet::new());
        }
    }
    let after = paths(&index)?;
    Ok(before.difference(&after).cloned().collect())
}

/// A scratch folder for the unsent edits that only this user can enter,
/// mode 0700 from its creation.
fn private_scratch() -> Result<tempfile::TempDir, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("codeflow-release-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir()
        .map_err(|error| format!("cannot make a scratch folder: {error}"))
}

/// Write `bytes` to a new file that is mode 0600 from its first byte.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| {
            format!(
                "cannot write scratch file '{}': {error}",
                crate::git::display_path(path)
            )
        })
}

/// Try both patches before anything is reset: apply them with
/// `git apply --check` and then for real to a scratch index built from
/// HEAD, and compare the result with the real index and with the tracked
/// working files. A patch that does not apply, or that gives back other
/// bytes, stops the release while the work is still in place.
fn verify_patches_restore(
    worktree: &Path,
    staged: &[u8],
    unstaged: &[u8],
    untracked: &BTreeSet<&[u8]>,
) -> Result<(), String> {
    let shown = crate::git::display_path(worktree);
    let refuse = |what: &str| {
        format!(
            "refusing to clean worktree '{shown}': {what}; nothing was reset. Commit the \
             changes or copy them out of the worktree, then rerun `codeflow work release`"
        )
    };
    let scratch = private_scratch()?;
    let staged_file = scratch.path().join("staged.patch");
    let unstaged_file = scratch.path().join("unstaged.patch");
    write_private(&staged_file, staged)?;
    write_private(&unstaged_file, unstaged)?;
    let objects = scratch.path().join("objects");
    std::fs::create_dir(&objects)
        .map_err(|error| format!("cannot make a scratch object folder: {error}"))?;
    let alternate = git_path(worktree, "objects")?;
    let real_index = git_path(worktree, "index")?;
    let in_scratch = |name: &str| scratch.path().join(name);
    let (index_path, real_copy) = (in_scratch("index"), in_scratch("real-index"));
    let index = ScratchIndex {
        index: &index_path,
        objects: &objects,
        alternate: &alternate,
    };
    // A copy, so neither the real index nor the object store changes.
    std::fs::copy(&real_index, &real_copy)
        .map_err(|error| format!("cannot copy the index of '{shown}': {error}"))?;
    let real = ScratchIndex {
        index: &real_copy,
        ..index
    };

    let real_index_tree = tree_id(worktree, &real)?;
    run_neutral_str(worktree, Some(&index), &["read-tree", "HEAD"])?;
    let apply = |patch: &[u8], file: &Path, name: &str| -> Result<(), String> {
        if patch.is_empty() {
            return Ok(());
        }
        for check in [true, false] {
            let mut args = vec![OsStr::new("apply"), OsStr::new("--cached")];
            if check {
                args.push(OsStr::new("--check"));
            }
            args.push(file.as_os_str());
            run_neutral(worktree, Some(&index), &args).map_err(|error| {
                refuse(&format!("the saved {name} patch does not apply ({error})"))
            })?;
        }
        Ok(())
    };
    apply(staged, &staged_file, "staged")?;
    if tree_id(worktree, &index)? != real_index_tree {
        return Err(refuse(
            "the saved staged patch does not give back the staged content exactly",
        ));
    }
    apply(unstaged, &unstaged_file, "unstaged")?;
    let lost = raw_bytes_not_restored(worktree, &index, untracked)?;
    if !lost.is_empty() {
        // Committing would normalize them too, so only a copy keeps them.
        return Err(format!(
            "refusing to clean worktree '{shown}': Git cannot give back the exact bytes of {} \
             (a clean filter or a change of line ends makes what it saves differ from the \
             file); nothing was reset. Copy these files out of the worktree, then rerun \
             `codeflow work release`",
            lost.join(", ")
        ));
    }
    Ok(())
}

/// The changed tracked files whose bytes on disk differ from what a restore
/// would write. A restore writes each restored blob through the smudge
/// filters and line-end rules, as `cat-file --filters` does; the reset then
/// would destroy every byte that this round trip changes. Compared with
/// the raw file, not with the form Git normalizes, so no filter can hide
/// a difference.
///
/// A path the restored index lacks but the disk has is a new untracked file
/// (for example after a staged deletion); the bundle of untracked files
/// holds its bytes, so it is not lost.
fn raw_bytes_not_restored(
    worktree: &Path,
    restored: &ScratchIndex<'_>,
    untracked: &BTreeSet<&[u8]>,
) -> Result<Vec<String>, String> {
    let changed = changed_tracked_paths(worktree)?;
    let listing = run_neutral_str(worktree, Some(restored), &["ls-files", "-s", "-z"])?;
    let mut entries = BTreeMap::new();
    for line in listing
        .split(|byte| *byte == 0)
        .filter(|slice| !slice.is_empty())
    {
        // "<mode> <oid> <stage>\t<path>"
        let Some(tab) = line.iter().position(|byte| *byte == b'\t') else {
            return Err("cannot read the scratch index".to_string());
        };
        let fields: Vec<&[u8]> = line[..tab].split(|byte| *byte == b' ').collect();
        if fields.len() != 3 {
            return Err("cannot read the scratch index".to_string());
        }
        let mode = String::from_utf8_lossy(fields[0]).into_owned();
        let oid = String::from_utf8_lossy(fields[1]).into_owned();
        entries.insert(line[tab + 1..].to_vec(), (mode, oid));
    }

    let mut lost = Vec::new();
    for name in changed {
        let shown = GitName::from_bytes(&name).display().to_string();
        let rel = GitName::from_bytes(&name)
            .os_path()
            .map_err(|error| format!("cannot represent path '{shown}': {error}"))?;
        let mut path_option = OsString::from("--path=");
        path_option.push(rel.as_os_str());
        let full = worktree.join(rel);
        let on_disk = std::fs::symlink_metadata(&full).ok();
        let same = match (on_disk, entries.get(&name)) {
            (None, None) => true,
            (Some(_), None) => untracked.contains(name.as_slice()),
            (None, Some(_)) => false,
            // A submodule's own working tree is not reset here.
            (Some(_), Some((mode, _))) if mode == "160000" => true,
            (Some(meta), Some((mode, oid))) if meta.file_type().is_symlink() => {
                let target = std::fs::read_link(&full)
                    .map_err(|error| format!("cannot read link '{shown}': {error}"))?;
                mode == "120000"
                    && run_neutral_str(worktree, Some(restored), &["cat-file", "blob", oid])?
                        == os_str_bytes(target.as_os_str())
            }
            (Some(meta), Some((mode, oid))) => {
                let raw = std::fs::read(&full)
                    .map_err(|error| format!("cannot read '{shown}': {error}"))?;
                let written = run_neutral(
                    worktree,
                    Some(restored),
                    &[
                        OsStr::new("cat-file"),
                        OsStr::new("--filters"),
                        &path_option,
                        OsStr::new(oid),
                    ],
                )?;
                mode != "120000" && exec_matches(&meta, mode) && written == raw
            }
        };
        if !same {
            lost.push(shown);
        }
    }
    Ok(lost)
}

/// Whether the executable bit on disk matches the restored mode.
fn exec_matches(meta: &std::fs::Metadata, mode: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        (meta.permissions().mode() & 0o100 != 0) == (mode == "100755")
    }
    #[cfg(not(unix))]
    {
        let _ = (meta, mode);
        true
    }
}

/// `reset --hard HEAD` writes HEAD's tree. Ignored content where that tree
/// has an entry is deleted, and the bundle leaves ignored files out.
fn refuse_ignored_in_the_way(worktree: &Path) -> Result<(), String> {
    let shown = crate::git::display_path(worktree);
    let planned = crate::git::ignored::Planned {
        trees: vec!["HEAD".to_string()],
        ranges: Vec::new(),
    };
    let found = crate::git::ignored::in_the_way(worktree, &planned).map_err(|error| {
        format!("cannot check the ignored files of worktree '{shown}': {error}")
    })?;
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "refusing to clean worktree '{shown}': {}",
        crate::git::ignored::stop_text(&found, "the reset of this worktree")
    ))
}

/// The bundle saves bytes and modes, not extended attributes (on macOS also
/// resource forks). Stop, naming every file the reset or clean would rewrite
/// or delete that carries one, before anything is reset. The marks the system
/// sets do not stop it; the files that carry them are returned, to be named.
/// Whether an `SELinux` label is the system's default is not known here: that
/// needs the policy's own table of labels. So every label is named.
fn check_unsaved_attributes(
    worktree: &Path,
    untracked: &[GitName],
) -> Result<Vec<LostMarks>, String> {
    let shown = crate::git::display_path(worktree);
    let mut paths = changed_tracked_paths(worktree)?;
    paths.extend(untracked.iter().map(|name| name.bytes().to_vec()));
    let mut found = Vec::new();
    let mut lost = Vec::new();
    for path in &paths {
        let name = GitName::from_bytes(path);
        let rel = name
            .os_path()
            .map_err(|error| format!("cannot represent path '{}': {error}", name.display()))?;
        let full = worktree.join(rel);
        if std::fs::symlink_metadata(&full).is_err() {
            continue;
        }
        let (marks, attributes): (Vec<String>, Vec<String>) = extended_attribute_names(&full)?
            .into_iter()
            .partition(|attribute| SYSTEM_SET_ATTRIBUTES.contains(&attribute.as_str()));
        if !attributes.is_empty() {
            found.push(format!("{} ({})", name.display(), attributes.join(", ")));
        }
        if !marks.is_empty() {
            lost.push(LostMarks {
                path: name.display().to_string(),
                marks,
            });
        }
    }
    if found.is_empty() {
        return Ok(lost);
    }
    Err(format!(
        "refusing to clean worktree '{shown}': the recovery bundle cannot save extended \
         attributes, and the reset would drop them from: {}; nothing was reset. Copy these \
         files out of the worktree with their attributes, or remove the attributes, then rerun \
         `codeflow work release`",
        found.join("; ")
    ))
}

/// The names of the extended attributes of `path`, without following a
/// symbolic link. A file system without attributes has none.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(clippy::let_and_return)]
fn extended_attribute_names(path: &Path) -> Result<Vec<String>, String> {
    use std::os::unix::ffi::OsStrExt as _;
    let shown = crate::git::display_path(path);
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("path '{shown}' holds a NUL byte"))?;
    let list = |buffer: *mut libc::c_char, size: usize| -> isize {
        // SAFETY: `c_path` is NUL-terminated; `buffer` is null with size 0,
        // or points to `size` writable bytes.
        #[cfg(target_os = "macos")]
        let got = unsafe { libc::listxattr(c_path.as_ptr(), buffer, size, libc::XATTR_NOFOLLOW) };
        // SAFETY: as above.
        #[cfg(target_os = "linux")]
        let got = unsafe { libc::llistxattr(c_path.as_ptr(), buffer, size) };
        got
    };
    let failed = |error: std::io::Error| {
        format!("cannot read the extended attributes of '{shown}': {error}")
    };
    loop {
        let needed = list(std::ptr::null_mut(), 0);
        if needed < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENOTSUP) {
                return Ok(Vec::new());
            }
            return Err(failed(error));
        }
        if needed == 0 {
            return Ok(Vec::new());
        }
        let mut buffer = vec![0u8; needed.unsigned_abs()];
        let got = list(buffer.as_mut_ptr().cast(), buffer.len());
        if got < 0 {
            let error = std::io::Error::last_os_error();
            // The list grew between the two calls: ask again.
            if error.raw_os_error() == Some(libc::ERANGE) {
                continue;
            }
            return Err(failed(error));
        }
        buffer.truncate(got.unsigned_abs());
        return Ok(buffer
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect());
    }
}

/// Reads no attributes on this platform. The `Result` matches the function
/// above, which can fail.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[allow(clippy::unnecessary_wraps)]
fn extended_attribute_names(_path: &Path) -> Result<Vec<String>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = crate::git::command()
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write_file(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn task_record(id: &str, status: &str) -> String {
        format!(
            "---\nid: {id}\nepic_id: null\nstandalone_reason: bounded work\nintegration_target: main\ntitle: sample {id}\nstatus: {status}\nwork_type: feat\nspecs: []\ndepends_on: []\ncreated: 2026-12-02\n---\n\n## Description\nSample.\n"
        )
    }

    fn repo_fixture(status: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run_git(root, &["init", "-q", "-b", "main"]);
        run_git(root, &["config", "user.name", "t"]);
        run_git(root, &["config", "user.email", "t@example.test"]);
        run_git(root, &["config", "core.autocrlf", "false"]);
        write_file(
            root,
            "project-management/tasks/TSK-001.md",
            &task_record("TSK-001", status),
        );
        write_file(root, "src/lib.rs", "pub fn v() -> u32 { 1 }\n");
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-qm", "docs: initial fixture"]);
        dir
    }

    fn record_claim_base(root: &Path, task: &str, branch: &str, revision: &str) {
        let base = claim_base::Base {
            source: "refs/heads/main".to_string(),
            revision: revision.to_string(),
            pins: Vec::new(),
        };
        claim_base::record(root, task, branch, "main", &base).unwrap();
    }

    #[test]
    fn unit_release_clean_cancelled_and_abandoned_claims() {
        for status in ["cancelled", "abandoned", "todo"] {
            let dir = repo_fixture(status);
            let root = dir.path();
            let base_sha = run_git(root, &["rev-parse", "HEAD"]);
            run_git(root, &["branch", "task/TSK-001-sample"]);
            record_claim_base(root, "TSK-001", "task/TSK-001-sample", &base_sha);

            let outcome = release(root, "TSK-001", false).unwrap();
            assert_eq!(outcome.branch, "task/TSK-001-sample");
            assert!(outcome.local_deleted);
            assert!(outcome.claim_ref_deleted);
            assert!(outcome.recovery_bundles.is_empty());
            assert!(run_git(root, &["branch", "--list", "task/TSK-001-sample"]).is_empty());
        }
    }

    #[test]
    fn unit_release_refuses_unmerged_commits_with_count_and_sha() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["switch", "-qc", "task/TSK-001-sample"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-sample", &base_sha);
        write_file(root, "src/extra.rs", "pub fn extra() {}\n");
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-qm", "feat: extra commit"]);
        let sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["switch", "-q", "main"]);

        let error = release(root, "TSK-001", false).unwrap_err().to_string();
        assert!(error.contains("1 unmerged commit"), "{error}");
        assert!(error.contains(&sha), "{error}");
        assert_eq!(run_git(root, &["rev-parse", "task/TSK-001-sample"]), sha);
    }

    #[test]
    fn unit_release_saves_and_restores_recovery_bundle_for_dirty_linked_worktree() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["branch", "task/TSK-001-sample"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-sample", &base_sha);

        let wt_holder = tempfile::tempdir().unwrap();
        let wt = wt_holder.path().join("linked");
        run_git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "task/TSK-001-sample",
            ],
        );
        // Different staged vs unstaged versions on src/lib.rs, plus untracked
        // file with spaces/quotes, binary executable, and symlink.
        // Windows forbids `"` in NTFS filenames, so use single quotes there.
        #[cfg(unix)]
        let quoted_rel = "notes/my \"quoted\" draft.txt";
        #[cfg(not(unix))]
        let quoted_rel = "notes/my 'quoted' draft.txt";
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        run_git(&wt, &["add", "src/lib.rs"]);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 99 }\n");
        write_file(&wt, quoted_rel, "unsaved draft\n");
        let bin_path = wt.join("bin/raw.bin");
        std::fs::create_dir_all(bin_path.parent().unwrap()).unwrap();
        let bin_bytes: Vec<u8> = vec![0x00, 0x80, 0xff, 0xfe, 0x42];
        std::fs::write(&bin_path, &bin_bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("../src/lib.rs", wt.join("lib_link")).unwrap();
        }

        let outcome = release(root, "TSK-001", false).unwrap();
        assert_eq!(outcome.recovery_bundles.len(), 1);
        let bundle = &outcome.recovery_bundles[0];
        assert!(bundle.manifest_path.is_file());
        assert!(!bundle.dir.starts_with(&wt));
        let manifest_bytes = std::fs::read(&bundle.manifest_path).unwrap();
        assert_eq!(sha256_hex(&manifest_bytes), bundle.manifest_sha256);
        assert!(run_git(&wt, &["status", "--porcelain"]).is_empty());
        assert!(run_git(root, &["branch", "--list", "task/TSK-001-sample"]).is_empty());

        // Full lossless round-trip restoration via restore_recovery_bundle.
        restore_recovery_bundle(&bundle.dir, &wt).unwrap();
        assert_eq!(
            run_git(&wt, &["show", ":src/lib.rs"]),
            "pub fn v() -> u32 { 2 }"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
            "pub fn v() -> u32 { 99 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join(quoted_rel)).unwrap(),
            "unsaved draft\n"
        );
        assert_eq!(std::fs::read(wt.join("bin/raw.bin")).unwrap(), bin_bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::symlink_metadata(wt.join("bin/raw.bin"))
                .unwrap()
                .permissions()
                .mode();
            assert_ne!(mode & 0o111, 0, "executable bit must round-trip");
            assert_eq!(
                std::fs::read_link(wt.join("lib_link")).unwrap(),
                PathBuf::from("../src/lib.rs")
            );
        }
    }

    /// A cancelled claim on `task/TSK-001-sample` checked out in a linked
    /// worktree, whose path is returned with the folder that holds it.
    fn claimed_linked_worktree(root: &Path) -> (tempfile::TempDir, PathBuf) {
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["branch", "task/TSK-001-sample"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-sample", &base_sha);
        let holder = tempfile::tempdir().unwrap();
        let wt = holder.path().join("linked");
        run_git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "task/TSK-001-sample",
            ],
        );
        (holder, wt)
    }

    /// Release with a staged and an unstaged edit, restore the bundle, and
    /// check that both came back.
    fn assert_release_round_trips(root: &Path, wt: &Path) {
        write_file(wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        run_git(wt, &["add", "src/lib.rs"]);
        write_file(wt, "src/lib.rs", "pub fn v() -> u32 { 3 }\n");

        let outcome = release(root, "TSK-001", false).unwrap();
        assert_eq!(outcome.recovery_bundles.len(), 1);
        restore_recovery_bundle(&outcome.recovery_bundles[0].dir, wt).unwrap();

        assert_eq!(
            run_git(wt, &["show", ":src/lib.rs"]),
            "pub fn v() -> u32 { 2 }"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
            "pub fn v() -> u32 { 3 }\n"
        );
    }

    #[test]
    fn a6_the_patch_ignores_prefix_and_colour_settings() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        run_git(root, &["config", "diff.noprefix", "true"]);
        run_git(root, &["config", "diff.mnemonicPrefix", "true"]);
        run_git(root, &["config", "color.diff", "always"]);
        let (_holder, wt) = claimed_linked_worktree(root);
        assert_release_round_trips(root, &wt);
    }

    #[cfg(unix)]
    #[test]
    fn a6_the_patch_ignores_an_external_diff_program() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let tool = tempfile::tempdir().unwrap();
        let script = tool.path().join("show-diff");
        std::fs::write(&script, "#!/bin/sh\necho 'the files differ'\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        run_git(root, &["config", "diff.external", script.to_str().unwrap()]);
        let (_holder, wt) = claimed_linked_worktree(root);
        assert_release_round_trips(root, &wt);
    }

    #[cfg(unix)]
    #[test]
    fn a6_the_patch_ignores_a_text_conversion() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        write_file(root, ".git/info/attributes", "*.rs diff=shout\n");
        run_git(root, &["config", "diff.shout.textconv", "tr a-z A-Z <"]);
        let (_holder, wt) = claimed_linked_worktree(root);
        assert_release_round_trips(root, &wt);
    }

    fn assert_release_stops_and_keeps(root: &Path, wt: &Path, name: &str, file: &str, kept: &str) {
        let error = release(root, "TSK-001", false).unwrap_err().to_string();
        assert!(error.contains(name), "{error}");
        assert!(!error.contains("force"), "{error}");
        assert_eq!(std::fs::read_to_string(wt.join(file)).unwrap(), kept);
        assert!(!run_git(root, &["branch", "--list", "task/TSK-001-sample"]).is_empty());
    }

    #[test]
    fn a6_an_ignored_folder_in_the_place_of_a_tracked_file_stops_release() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        write_file(root, ".git/info/exclude", "/src/lib.rs/\n");
        let (_holder, wt) = claimed_linked_worktree(root);
        std::fs::remove_file(wt.join("src/lib.rs")).unwrap();
        write_file(&wt, "src/lib.rs/obj.o", "built\n");
        assert_release_stops_and_keeps(root, &wt, "src/lib.rs", "src/lib.rs/obj.o", "built\n");
    }

    #[test]
    fn a6_an_ignored_file_at_a_tracked_path_stops_release() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        write_file(root, ".git/info/exclude", "/src/lib.rs\n");
        let (_holder, wt) = claimed_linked_worktree(root);
        run_git(&wt, &["rm", "-q", "--cached", "src/lib.rs"]);
        write_file(&wt, "src/lib.rs", "my edit\n");
        assert_release_stops_and_keeps(root, &wt, "src/lib.rs", "src/lib.rs", "my edit\n");
    }

    /// The copy `move_aside` made of `name`.
    fn copy_of(aside: &MovedAside, name: &str) -> PathBuf {
        aside
            .moved
            .iter()
            .find(|(path, _)| path.as_slice() == name.as_bytes())
            .map(|(_, copy)| copy.clone())
            .unwrap()
    }

    #[test]
    fn a6_files_saved_again_after_the_check_keep_their_new_bytes() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        write_file(&wt, "notes/draft.txt", "first\n");
        write_file(&wt, "notes/other.txt", "unchanged\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        // Saved again after the check, before the reset.
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 3 }\n");
        write_file(&wt, "notes/draft.txt", "second\n");
        let holder = tempfile::tempdir().unwrap();

        let aside = move_aside(&wt, &payload.snapshot, &holder.path().join("moved")).unwrap();

        assert_eq!(
            std::fs::read_to_string(copy_of(&aside, "src/lib.rs")).unwrap(),
            "pub fn v() -> u32 { 3 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(copy_of(&aside, "notes/draft.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(aside.kept.len(), 2, "{:?}", aside.kept);
        assert!(aside.kept.iter().any(|entry| entry.contains("src/lib.rs")));
        assert!(aside
            .kept
            .iter()
            .any(|entry| entry.contains("notes/draft.txt")));
        assert!(copy_of(&aside, "notes/other.txt").is_file());
        assert!(!wt.join("src/lib.rs").exists() && !wt.join("notes/draft.txt").exists());
    }

    #[test]
    fn a6_a_file_saved_after_the_move_stops_the_reset() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        let holder = tempfile::tempdir().unwrap();
        let aside = move_aside(&wt, &payload.snapshot, &holder.path().join("moved")).unwrap();
        // An editor writes the file again between the move and the reset.
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 4 }\n");

        let error = ensure_paths_still_empty(&wt, &payload.snapshot, &aside).unwrap_err();

        assert!(error.contains("src/lib.rs"), "{error}");
        assert_eq!(
            std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
            "pub fn v() -> u32 { 4 }\n"
        );
        // The moved copy could not go back over it, and is named.
        assert!(error.contains("not moved back"), "{error}");
    }

    #[test]
    fn a6_the_name_list_is_written_first_and_every_copy_stays() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        write_file(&wt, "notes/draft.txt", "saved\n");

        let outcome = release(root, "TSK-001", false).unwrap();

        let mut moved = outcome.recovery_bundles[0].dir.clone().into_os_string();
        moved.push(".moved");
        let moved = PathBuf::from(moved);
        let list: serde_json::Value =
            serde_json::from_slice(&std::fs::read(moved.join("moved-files.json")).unwrap())
                .unwrap();
        let entries = list.as_array().unwrap();
        for entry in entries {
            let copy = moved.join(entry["copy"].as_str().unwrap());
            assert!(copy.is_file(), "{copy:?} must stay after the release");
        }
        let draft = entries
            .iter()
            .find(|entry| entry["path"] == "notes/draft.txt")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(moved.join(draft["copy"].as_str().unwrap())).unwrap(),
            "saved\n"
        );
        assert!(
            outcome
                .left_in_place
                .iter()
                .any(|entry| entry.contains("moved-files.json")),
            "{:?}",
            outcome.left_in_place
        );
    }

    #[test]
    fn a6_a_failed_move_names_the_list() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "notes/draft.txt", "saved\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        // The folder on the way turns into a file: the move must stop.
        std::fs::remove_file(wt.join("notes/draft.txt")).unwrap();
        std::fs::remove_dir(wt.join("notes")).unwrap();
        write_file(&wt, "notes", "a file now\n");
        let holder = tempfile::tempdir().unwrap();
        let moved = holder.path().join("moved");

        let Err(error) = move_aside(&wt, &payload.snapshot, &moved) else {
            panic!("the move must stop");
        };

        assert!(error.contains("moved-files.json"), "{error}");
        assert!(moved.join("moved-files.json").is_file());
    }

    #[test]
    fn a6_the_way_back_never_overwrites_and_names_both_copies() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "notes/draft.txt", "moved\n");
        write_file(&wt, "notes/other.txt", "back\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        let holder = tempfile::tempdir().unwrap();
        let aside = move_aside(&wt, &payload.snapshot, &holder.path().join("moved")).unwrap();
        write_file(&wt, "notes/draft.txt", "written meanwhile\n");

        let not_back = move_back(&wt, &aside);

        assert_eq!(
            std::fs::read_to_string(wt.join("notes/draft.txt")).unwrap(),
            "written meanwhile\n"
        );
        let copy = copy_of(&aside, "notes/draft.txt");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "moved\n");
        assert_eq!(not_back.len(), 1, "{not_back:?}");
        assert!(not_back[0].contains("notes/draft.txt"), "{not_back:?}");
        assert!(
            not_back[0].contains(&crate::git::display_path(&copy)),
            "{not_back:?}"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("notes/other.txt")).unwrap(),
            "back\n"
        );
        // The way back keeps the recovery copy too.
        assert_eq!(
            std::fs::read_to_string(copy_of(&aside, "notes/other.txt")).unwrap(),
            "back\n"
        );
    }

    #[test]
    fn a6_a_clean_file_saved_while_others_move_stops_the_reset() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        let holder = tempfile::tempdir().unwrap();
        let aside = move_aside(&wt, &payload.snapshot, &holder.path().join("moved")).unwrap();
        // A file that was clean at the check is saved now.
        let record = "project-management/tasks/TSK-001.md";
        write_file(&wt, record, "edited in the meantime\n");

        let error = ensure_paths_still_empty(&wt, &payload.snapshot, &aside).unwrap_err();

        assert!(error.contains(record), "{error}");
        assert_eq!(
            std::fs::read_to_string(wt.join(record)).unwrap(),
            "edited in the meantime\n"
        );
    }

    #[test]
    fn a6_a_replaced_folder_above_an_untouched_file_is_named() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        let holder = tempfile::tempdir().unwrap();
        let aside = move_aside(&wt, &payload.snapshot, &holder.path().join("moved")).unwrap();
        // The folder of a file the check found clean becomes a file.
        std::fs::remove_dir_all(wt.join("project-management/tasks")).unwrap();
        write_file(&wt, "project-management/tasks", "a file now\n");

        let error = ensure_paths_still_empty(&wt, &payload.snapshot, &aside).unwrap_err();

        // The message shows the folder with the platform's separator.
        let named = format!(
            "project-management{}tasks (a file or link where a folder belongs)",
            std::path::MAIN_SEPARATOR
        );
        assert!(error.contains(&named), "{named} missing: {error}");
        assert!(!error.contains("TSK-001.md"), "{error}");
    }

    #[test]
    fn a6_a_file_in_place_of_a_folder_on_the_way_stops_the_reset() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        let payload = capture_worktree_payload(&wt).unwrap();
        let holder = tempfile::tempdir().unwrap();
        let aside = move_aside(&wt, &payload.snapshot, &holder.path().join("moved")).unwrap();
        // `src` becomes a file: lstat of src/lib.rs now fails with ENOTDIR.
        std::fs::remove_dir(wt.join("src")).unwrap();
        write_file(&wt, "src", "a file now\n");

        let error = ensure_paths_still_empty(&wt, &payload.snapshot, &aside).unwrap_err();

        assert!(error.contains("src"), "{error}");
        assert_eq!(
            std::fs::read_to_string(wt.join("src")).unwrap(),
            "a file now\n"
        );
    }

    #[test]
    fn a6_the_reset_keeps_a_tracked_file_whose_untracked_twin_matches_head() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        // A staged deletion, and an untracked file at the path with HEAD's bytes.
        run_git(&wt, &["rm", "-q", "--cached", "src/lib.rs"]);

        release(root, "TSK-001", false).unwrap();

        assert_eq!(
            std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
            "pub fn v() -> u32 { 1 }\n",
            "the reset wrote it back and nothing removed it"
        );
        assert!(run_git(&wt, &["status", "--porcelain"]).is_empty());
    }

    #[test]
    fn a6_a_staged_deletion_with_a_new_file_at_its_path_round_trips() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        run_git(&wt, &["rm", "-q", "--cached", "src/lib.rs"]);
        write_file(&wt, "src/lib.rs", "a new file\n");

        let outcome = release(root, "TSK-001", false).unwrap();
        restore_recovery_bundle(&outcome.recovery_bundles[0].dir, &wt).unwrap();

        assert!(run_git(&wt, &["ls-files", "src/lib.rs"]).is_empty());
        assert_eq!(
            std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
            "a new file\n"
        );
    }

    #[test]
    fn a6_release_removes_only_what_the_bundle_holds_and_names_the_rest() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "notes/draft.txt", "saved\n");
        // The bundle holds files, not folders: an empty folder is not in it.
        std::fs::create_dir_all(wt.join("kept/empty")).unwrap();

        let outcome = release(root, "TSK-001", false).unwrap();

        assert!(
            !wt.join("notes").exists(),
            "the saved file and its folder go"
        );
        assert!(wt.join("kept/empty").is_dir(), "the empty folder stays");
        assert!(
            outcome
                .left_in_place
                .iter()
                .any(|entry| entry.contains("kept/")),
            "{:?}",
            outcome.left_in_place
        );
        restore_recovery_bundle(&outcome.recovery_bundles[0].dir, &wt).unwrap();
        assert_eq!(
            std::fs::read_to_string(wt.join("notes/draft.txt")).unwrap(),
            "saved\n"
        );
    }

    #[test]
    fn a6_line_ends_that_git_would_change_stop_release() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        // Git stores CRLF as LF and writes LF back, so the CR bytes would go.
        run_git(root, &["config", "core.autocrlf", "input"]);
        let (_holder, wt) = claimed_linked_worktree(root);
        let raw = b"pub fn v() -> u32 { 2 }\r\n";
        std::fs::write(wt.join("src/lib.rs"), raw).unwrap();

        let error = release(root, "TSK-001", false).unwrap_err().to_string();

        assert!(error.contains("src/lib.rs"), "{error}");
        assert!(error.contains("Copy these files out"), "{error}");
        assert_eq!(std::fs::read(wt.join("src/lib.rs")).unwrap(), raw);
    }

    #[test]
    fn a6_the_check_writes_no_unsent_edit_into_the_object_store() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        let unsent = "pub fn v() -> u32 { 424242 }\n";
        write_file(&wt, "src/lib.rs", unsent);
        let unsent_path = wt.join("src/lib.rs");
        let blob = run_git(
            root,
            &["hash-object", "--no-filters", unsent_path.to_str().unwrap()],
        );

        release(root, "TSK-001", false).unwrap();

        let present = crate::git::command()
            .arg("-C")
            .arg(root)
            .args(["cat-file", "-e", &blob])
            .output()
            .unwrap();
        assert!(
            !present.status.success(),
            "the unsent edit {blob} entered the object store"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a6_the_scratch_folder_and_its_patches_are_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let scratch = private_scratch().unwrap();
        assert_eq!(mode(scratch.path()), 0o700);
        let patch = scratch.path().join("staged.patch");
        write_private(&patch, b"diff").unwrap();
        assert_eq!(mode(&patch), 0o600);
        assert_eq!(std::fs::read(&patch).unwrap(), b"diff");
        // A second write never reuses a file someone else placed there.
        assert!(write_private(&patch, b"other").is_err());
    }

    /// `false` where the file system of the temporary folder holds no
    /// attributes.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn set_attribute(path: &Path, name: &str, value: &[u8]) -> bool {
        use std::os::unix::ffi::OsStrExt as _;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let name = std::ffi::CString::new(name).unwrap();
        // SAFETY: both strings are NUL-terminated and the value outlives the call.
        #[cfg(target_os = "macos")]
        let set = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        // SAFETY: as above.
        #[cfg(target_os = "linux")]
        let set = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        };
        set == 0
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a6_an_extended_attribute_that_cannot_be_saved_stops_release() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "notes.txt", "my notes\n");
        if !set_attribute(&wt.join("notes.txt"), "user.codeflow-test", b"kept") {
            return;
        }
        let error = release(root, "TSK-001", false).unwrap_err().to_string();
        assert!(error.contains("notes.txt"), "{error}");
        assert!(error.contains("user.codeflow-test"), "{error}");
        assert_eq!(
            std::fs::read_to_string(wt.join("notes.txt")).unwrap(),
            "my notes\n"
        );
    }

    /// The reset rewrites a file whose staged content differs from `HEAD`
    /// also when the file itself is back at `HEAD`'s content.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a6_an_attribute_on_a_file_changed_only_in_the_index_stops_release() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        let committed = std::fs::read_to_string(wt.join("src/lib.rs")).unwrap();
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        run_git(&wt, &["add", "src/lib.rs"]);
        write_file(&wt, "src/lib.rs", &committed);
        if !set_attribute(&wt.join("src/lib.rs"), "user.codeflow-test", b"kept") {
            return;
        }
        let error = release(root, "TSK-001", false).unwrap_err().to_string();
        assert!(error.contains("src/lib.rs"), "{error}");
        assert!(error.contains("user.codeflow-test"), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a6_a_file_with_a_quarantine_mark_is_named_before_the_reset() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let (_holder, wt) = claimed_linked_worktree(root);
        write_file(&wt, "notes.txt", "my notes\n");
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        let mark = "com.apple.quarantine";
        for name in ["notes.txt", "src/lib.rs"] {
            assert!(set_attribute(&wt.join(name), mark, b"0081;00000000;test;"));
        }
        let mut named = Vec::new();
        let outcome = release_naming_marks(root, "TSK-001", false, &mut |worktree, lost| {
            assert_eq!(
                std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
                "my notes\n",
                "the files are named before the reset"
            );
            assert_eq!(
                std::fs::read_to_string(worktree.join("src/lib.rs")).unwrap(),
                "pub fn v() -> u32 { 2 }\n"
            );
            named.extend_from_slice(lost);
        })
        .unwrap();
        for name in ["notes.txt", "src/lib.rs"] {
            assert!(
                named
                    .iter()
                    .any(|lost| lost.path == name && lost.marks.iter().any(|one| one == mark)),
                "{name}: {named:?}"
            );
        }
        assert_eq!(outcome.recovery_bundles[0].lost_marks, named);
        assert!(!wt.join("notes.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn unit_release_f1_refuses_special_fifo_before_cleanup() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["branch", "task/TSK-001-fifo"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-fifo", &base_sha);

        let wt_holder = tempfile::tempdir().unwrap();
        let wt = wt_holder.path().join("linked-fifo");
        run_git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "task/TSK-001-fifo",
            ],
        );
        let fifo_path = wt.join("pipe.fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo_path)
            .status()
            .unwrap();
        assert!(status.success(), "mkfifo failed");

        let err = release(root, "TSK-001", false).unwrap_err().to_string();
        assert!(
            err.contains("FIFO") || err.contains("unsupported"),
            "expected unsupported special file refusal, got: {err}"
        );
        assert!(std::fs::symlink_metadata(&fifo_path).is_ok());
        assert_eq!(
            run_git(root, &["rev-parse", "refs/heads/task/TSK-001-fifo"]),
            base_sha
        );
    }

    #[test]
    fn unit_release_refuses_complete_and_protected_floor() {
        let dir = repo_fixture("complete");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["branch", "task/TSK-001-done"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-done", &base_sha);
        let error = release(root, "TSK-001", false).unwrap_err().to_string();
        assert!(error.contains("complete"), "{error}");
        assert_eq!(
            run_git(root, &["branch", "--list", "task/TSK-001-done"]),
            "task/TSK-001-done"
        );

        let protected_err = release(root, "main", false).unwrap_err().to_string();
        assert!(protected_err.contains("protected"), "{protected_err}");
        let integ_err = release(root, "integration/EPC-001-line", false)
            .unwrap_err()
            .to_string();
        assert!(integ_err.contains("protected"), "{integ_err}");
    }

    #[test]
    fn unit_release_f2_refuses_symbolic_claim_ref_without_touching_main() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let main_sha = run_git(root, &["rev-parse", "refs/heads/main"]);
        run_git(
            root,
            &[
                "symbolic-ref",
                "refs/heads/task/TSK-001-sym",
                "refs/heads/main",
            ],
        );
        record_claim_base(root, "TSK-001", "task/TSK-001-sym", &main_sha);

        let err = release(root, "TSK-001", false).unwrap_err();
        let err_text = err.to_string();
        assert!(
            err_text.contains("symbolic"),
            "expected symbolic ref refusal, got: {err_text}"
        );
        assert_eq!(
            run_git(root, &["rev-parse", "refs/heads/main"]),
            main_sha,
            "refs/heads/main must remain untouched"
        );

        // Also refuse symbolic remote-tracking ref refs/remotes/origin/task/...
        let dir2 = repo_fixture("cancelled");
        let root2 = dir2.path();
        let main_sha2 = run_git(root2, &["rev-parse", "refs/heads/main"]);
        run_git(
            root2,
            &[
                "symbolic-ref",
                "refs/remotes/origin/task/TSK-001-rsym",
                "refs/heads/main",
            ],
        );
        let err2 = release(root2, "TSK-001", false).unwrap_err().to_string();
        assert!(
            err2.contains("symbolic"),
            "expected symbolic remote-tracking ref refusal, got: {err2}"
        );
        assert_eq!(run_git(root2, &["rev-parse", "refs/heads/main"]), main_sha2);
    }

    #[test]
    fn unit_release_f3_refuses_root_invoking_and_symlinked_recovery() {
        // (a) Claim branch checked out in primary/root checkout must be refused.
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["switch", "-qc", "task/TSK-001-root"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-root", &base_sha);
        let err = release(root, "TSK-001", false).unwrap_err();
        let err_text = err.to_string();
        assert!(
            err_text.contains("root")
                || err_text.contains("primary")
                || err_text.contains("invoking"),
            "expected root/invoking checkout refusal, got: {err_text}"
        );
        assert_eq!(
            run_git(root, &["branch", "--show-current"]),
            "task/TSK-001-root"
        );

        // (b) Invoked from inside a linked worktree on the claim branch must be refused.
        run_git(root, &["switch", "-q", "main"]);
        let wt_holder = tempfile::tempdir().unwrap();
        let wt = wt_holder.path().join("linked-invoking");
        run_git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "task/TSK-001-root",
            ],
        );
        let err = release(&wt, "TSK-001", false).unwrap_err();
        let err_text = err.to_string();
        assert!(
            err_text.contains("invoking") || err_text.contains("current checkout"),
            "expected invoking checkout refusal, got: {err_text}"
        );
        assert_eq!(
            run_git(&wt, &["branch", "--show-current"]),
            "task/TSK-001-root"
        );

        // (c) Symlinked <commondir>/codeflow/recovery must be refused with zero writes outside commondir.
        #[cfg(unix)]
        {
            write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 77 }\n");
            let outside = tempfile::tempdir().unwrap();
            let codeflow_dir = root.join(".git").join("codeflow");
            std::fs::create_dir_all(&codeflow_dir).unwrap();
            let recovery_link = codeflow_dir.join("recovery");
            std::os::unix::fs::symlink(outside.path(), &recovery_link).unwrap();

            let err = release(root, "TSK-001", false).unwrap_err();
            let err_text = err.to_string();
            assert!(
                err_text.contains("symlink"),
                "expected symlink refusal, got: {err_text}"
            );
            let outside_entries: Vec<_> = std::fs::read_dir(outside.path())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert!(
                outside_entries.is_empty(),
                "must write zero files outside commondir, found: {outside_entries:?}"
            );
        }
    }

    #[test]
    fn unit_release_f5_refuses_fast_forward_past_base_and_bare_branch() {
        // (a) Fast-forward landing past recorded claim base must be refused even on main first-parent line.
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["switch", "-qc", "task/TSK-001-ff"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-ff", &base_sha);
        write_file(root, "src/landed.rs", "pub fn landed() {}\n");
        run_git(root, &["add", "."]);
        run_git(root, &["commit", "-qm", "feat: fast-forward work"]);
        let landed_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["switch", "-q", "main"]);
        run_git(root, &["merge", "--ff-only", "-q", "task/TSK-001-ff"]);

        let err = release(root, "TSK-001", false).unwrap_err();
        let err_text = err.to_string();
        assert!(
            err_text.contains("landed") || err_text.contains("claim base"),
            "expected fast-forward landing refusal, got: {err_text}"
        );
        assert_eq!(run_git(root, &["rev-parse", "task/TSK-001-ff"]), landed_sha);

        // (b) Bare task/TSK-001-* branch without refs/codeflow/claims/ metadata must be refused.
        let dir2 = repo_fixture("cancelled");
        let root2 = dir2.path();
        run_git(root2, &["branch", "task/TSK-001-bare"]);
        let bare_err = release(root2, "TSK-001", false).unwrap_err();
        let bare_err_text = bare_err.to_string();
        assert!(
            bare_err_text.contains("claim base") || bare_err_text.contains("provenance"),
            "expected missing claim provenance refusal, got: {bare_err_text}"
        );
        assert_eq!(
            run_git(root2, &["branch", "--list", "task/TSK-001-bare"]),
            "task/TSK-001-bare"
        );
    }

    #[test]
    fn unit_release_r3_item1_preserves_exact_unix_mode_and_ignored_files_on_detach() {
        // (a) Private 0600 untracked file stays restricted in bundle and restores as 0600.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let dir = repo_fixture("cancelled");
            let root = dir.path();
            let base_sha = run_git(root, &["rev-parse", "HEAD"]);
            run_git(root, &["branch", "task/TSK-001-mode"]);
            record_claim_base(root, "TSK-001", "task/TSK-001-mode", &base_sha);

            let wt_holder = tempfile::tempdir().unwrap();
            let wt = wt_holder.path().join("linked-mode");
            run_git(
                root,
                &[
                    "worktree",
                    "add",
                    "-q",
                    wt.to_str().unwrap(),
                    "task/TSK-001-mode",
                ],
            );
            let secret_path = wt.join("secrets/token.key");
            std::fs::create_dir_all(secret_path.parent().unwrap()).unwrap();
            std::fs::write(&secret_path, "top-secret-token\n").unwrap();
            std::fs::set_permissions(&secret_path, std::fs::Permissions::from_mode(0o600)).unwrap();

            let outcome = release(root, "TSK-001", false).unwrap();
            assert_eq!(outcome.recovery_bundles.len(), 1);
            let bundle = &outcome.recovery_bundles[0];
            let stored_blob = bundle
                .artifacts
                .iter()
                .find(|art| art.kind == "untracked_file")
                .expect("stored untracked artifact");
            let stored_mode = std::fs::symlink_metadata(&stored_blob.path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                stored_mode & 0o077,
                0,
                "stored recovery blob must not widen permissions: {stored_mode:o}"
            );

            restore_recovery_bundle(&bundle.dir, &wt).unwrap();
            let restored_mode = std::fs::symlink_metadata(&secret_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777;
            assert_eq!(
                restored_mode, 0o600,
                "restored private file must keep exact 0600 permissions, got {restored_mode:o}"
            );
        }

        // (b) Detachment preserves ignored files even when target.tip now tracks that path.
        let dir2 = repo_fixture("cancelled");
        let root2 = dir2.path();
        write_file(root2, ".gitignore", "local.env\n");
        run_git(root2, &["add", ".gitignore"]);
        run_git(root2, &["commit", "-qm", "chore: ignore local.env"]);
        let base_sha2 = run_git(root2, &["rev-parse", "HEAD"]);
        run_git(root2, &["branch", "task/TSK-001-ignore"]);
        record_claim_base(root2, "TSK-001", "task/TSK-001-ignore", &base_sha2);

        let wt_holder2 = tempfile::tempdir().unwrap();
        let wt2 = wt_holder2.path().join("linked-ignore");
        run_git(
            root2,
            &[
                "worktree",
                "add",
                "-q",
                wt2.to_str().unwrap(),
                "task/TSK-001-ignore",
            ],
        );
        write_file(&wt2, "local.env", "LOCAL_ONLY_VALUE=keep\n");

        // Advance main (target.tip) to track local.env with different content.
        write_file(root2, "local.env", "TRACKED_ON_MAIN=overwrite\n");
        run_git(root2, &["add", "-f", "local.env"]);
        run_git(root2, &["commit", "-qm", "chore: track local.env on main"]);

        let outcome2 = release(root2, "TSK-001", false).unwrap();
        assert_eq!(outcome2.detached_worktrees.len(), 1);
        assert!(run_git(&wt2, &["branch", "--show-current"]).is_empty());
        assert!(run_git(&wt2, &["status", "--porcelain"]).is_empty());
        assert_eq!(
            std::fs::read_to_string(wt2.join("local.env")).unwrap(),
            "LOCAL_ONLY_VALUE=keep\n",
            "detachment must never overwrite uncaptured ignored files"
        );
    }

    #[test]
    fn unit_release_r3_item2_remote_refuses_primary_and_invoking_before_fetch() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let origin = tempfile::tempdir().unwrap();
        run_git(origin.path(), &["init", "--bare", "-q", "-b", "main"]);
        run_git(
            root,
            &["remote", "add", "origin", origin.path().to_str().unwrap()],
        );
        run_git(root, &["push", "-q", "-u", "origin", "main"]);

        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        let branch = "task/TSK-001-nofetch";
        run_git(root, &["branch", branch]);
        record_claim_base(root, "TSK-001", branch, &base_sha);
        run_git(root, &["push", "-q", "origin", branch]);

        // Push a remote-only commit from a peer clone so root lacks the object.
        let peer = tempfile::tempdir().unwrap();
        run_git(peer.path(), &["init", "-q", "-b", "main"]);
        run_git(peer.path(), &["config", "user.name", "t"]);
        run_git(peer.path(), &["config", "user.email", "t@example.test"]);
        run_git(
            peer.path(),
            &["remote", "add", "origin", origin.path().to_str().unwrap()],
        );
        run_git(peer.path(), &["fetch", "-q", "origin", branch]);
        run_git(peer.path(), &["checkout", "-q", "-B", branch, "FETCH_HEAD"]);
        write_file(peer.path(), "remote_only.txt", "only on origin\n");
        run_git(peer.path(), &["add", "."]);
        run_git(peer.path(), &["commit", "-qm", "feat: remote only"]);
        let remote_sha = run_git(peer.path(), &["rev-parse", "HEAD"]);
        run_git(peer.path(), &["push", "-q", "origin", branch]);
        let remote_oid = Oid::from_str(&remote_sha).unwrap();

        // Confirm local ODB does not have remote_oid initially.
        assert!(Repository::open(root)
            .unwrap()
            .find_commit(remote_oid)
            .is_err());

        // (a) Primary/root checkout on claim branch must refuse BEFORE fetching.
        run_git(root, &["switch", "-q", branch]);
        let err_primary = release(root, "TSK-001", true).unwrap_err().to_string();
        assert!(
            err_primary.contains("primary") || err_primary.contains("root"),
            "expected primary checkout refusal, got: {err_primary}"
        );
        assert!(
            Repository::open(root)
                .unwrap()
                .find_commit(remote_oid)
                .is_err(),
            "must fetch zero objects from origin when primary checkout refuses"
        );

        // (b) Invoking linked worktree on claim branch must refuse BEFORE fetching.
        run_git(root, &["switch", "-q", "main"]);
        let wt_holder = tempfile::tempdir().unwrap();
        let wt = wt_holder.path().join("linked-nofetch");
        run_git(
            root,
            &["worktree", "add", "-q", wt.to_str().unwrap(), branch],
        );
        let err_invoking = release(&wt, "TSK-001", true).unwrap_err().to_string();
        assert!(
            err_invoking.contains("invoking"),
            "expected invoking checkout refusal, got: {err_invoking}"
        );
        assert!(
            Repository::open(root)
                .unwrap()
                .find_commit(remote_oid)
                .is_err(),
            "must fetch zero objects from origin when invoking checkout refuses"
        );
    }

    #[test]
    fn unit_release_r3_item4_restore_refuses_symlink_escape_and_existing_conflict() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["branch", "task/TSK-001-restore-safe"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-restore-safe", &base_sha);

        let wt_holder = tempfile::tempdir().unwrap();
        let wt = wt_holder.path().join("linked-restore-safe");
        run_git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "task/TSK-001-restore-safe",
            ],
        );
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        run_git(&wt, &["add", "src/lib.rs"]);
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 3 }\n");
        write_file(&wt, "notes/private.txt", "restored payload\n");

        let outcome = release(root, "TSK-001", false).unwrap();
        let bundle = &outcome.recovery_bundles[0];

        // (a) Symlinked parent directory pointing outside worktree must be refused
        // BEFORE applying patches and with zero writes outside the worktree.
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), wt.join("notes")).unwrap();

            let err = restore_recovery_bundle(&bundle.dir, &wt).unwrap_err();
            assert!(
                err.contains("symlink") || err.contains("symbolic link"),
                "expected symlink refusal, got: {err}"
            );
            assert!(
                std::fs::read_dir(outside.path()).unwrap().next().is_none(),
                "must write zero files outside worktree through symlinked parent"
            );
            assert_eq!(
                std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
                "pub fn v() -> u32 { 1 }\n",
                "must not apply patches when untracked destination conflicts with symlink"
            );
            assert_eq!(
                run_git(&wt, &["show", ":src/lib.rs"]),
                "pub fn v() -> u32 { 1 }",
                "staged patch must not be applied on pre-conflict refusal"
            );
            std::fs::remove_file(wt.join("notes")).unwrap();
        }

        // (b) Existing destination untracked path must be refused BEFORE applying patches.
        write_file(&wt, "notes/private.txt", "preexisting content\n");
        let err_exists = restore_recovery_bundle(&bundle.dir, &wt).unwrap_err();
        assert!(
            err_exists.contains("exists") || err_exists.contains("conflict"),
            "expected existing-file conflict refusal, got: {err_exists}"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("notes/private.txt")).unwrap(),
            "preexisting content\n",
            "existing destination file must remain untouched"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("src/lib.rs")).unwrap(),
            "pub fn v() -> u32 { 1 }\n",
            "must not apply patches when destination untracked file already exists"
        );
        assert_eq!(
            run_git(&wt, &["show", ":src/lib.rs"]),
            "pub fn v() -> u32 { 1 }",
            "staged patch must not be applied when destination file already exists"
        );
    }

    #[test]
    fn unit_release_r3_item3_preclean_snapshot_verifier_catches_mutations() {
        let dir = repo_fixture("cancelled");
        let root = dir.path();
        let base_sha = run_git(root, &["rev-parse", "HEAD"]);
        run_git(root, &["branch", "task/TSK-001-snap"]);
        record_claim_base(root, "TSK-001", "task/TSK-001-snap", &base_sha);

        let wt_holder = tempfile::tempdir().unwrap();
        let wt = wt_holder.path().join("linked-snap");
        run_git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                wt.to_str().unwrap(),
                "task/TSK-001-snap",
            ],
        );
        write_file(&wt, "src/lib.rs", "pub fn v() -> u32 { 2 }\n");
        write_file(&wt, "notes/draft.txt", "v1\n");

        let baseline = capture_worktree_payload(&wt).unwrap().snapshot;
        verify_worktree_matches_snapshot(&wt, &baseline).unwrap();

        // 1. Adding a new untracked file must be caught.
        write_file(&wt, "notes/late.txt", "new\n");
        assert!(verify_worktree_matches_snapshot(&wt, &baseline).is_err());
        std::fs::remove_file(wt.join("notes/late.txt")).unwrap();
        verify_worktree_matches_snapshot(&wt, &baseline).unwrap();

        // 2. Modifying an existing untracked file must be caught.
        write_file(&wt, "notes/draft.txt", "v2\n");
        assert!(verify_worktree_matches_snapshot(&wt, &baseline).is_err());
        write_file(&wt, "notes/draft.txt", "v1\n");
        verify_worktree_matches_snapshot(&wt, &baseline).unwrap();

        // 3. Staging a previously unstaged edit must be caught.
        run_git(&wt, &["add", "src/lib.rs"]);
        assert!(verify_worktree_matches_snapshot(&wt, &baseline).is_err());
        run_git(&wt, &["reset", "-q", "HEAD", "--", "src/lib.rs"]);
        verify_worktree_matches_snapshot(&wt, &baseline).unwrap();

        // 4. Changing permissions on an untracked file must be caught.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let orig = std::fs::symlink_metadata(wt.join("notes/draft.txt"))
                .unwrap()
                .permissions();
            std::fs::set_permissions(
                wt.join("notes/draft.txt"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
            assert!(verify_worktree_matches_snapshot(&wt, &baseline).is_err());
            std::fs::set_permissions(wt.join("notes/draft.txt"), orig).unwrap();
            verify_worktree_matches_snapshot(&wt, &baseline).unwrap();
        }
    }
}
