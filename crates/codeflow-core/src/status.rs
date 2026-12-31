//! Generated status views — never stored (charter §3.1, principle 3).
//!
//! `codeflow status` computes everything live: current branch + worktrees
//! from git, in-flight work from the workgraph `MarkdownStore`, and the
//! capability table from `docs/capabilities.md`. Every tier degrades
//! gracefully: absent layers become notes, never errors.

use crate::workgraph::history;

use std::collections::BTreeMap;
use std::path::Path;

use crate::capability::{parse_capabilities, CapabilityEntry};
use crate::git::GitName;
use crate::models::{Epic, EpicFilter, Task, TaskFilter, TaskStatus};
use crate::terminal::{self, Line, Style, StyledBlock};
use crate::workgraph::readiness::{self, Backlog, State};
use crate::workgraph::{durable_work_tracking_enabled, MarkdownStore, RecordStore};

/// A git worktree attached to the repository.
#[derive(Debug, Clone)]
pub struct WorktreeInfo {
    pub name: String,
    pub path: String,
}

/// Read-only closeout advice for a linked worktree or an unattached local
/// branch. `CodeFlow` reports evidence; it never removes either resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupInfo {
    pub kind: String,
    /// The branch or worktree name as git holds it; status escapes it once,
    /// where it prints it (TSK-388).
    pub name: GitName,
    pub path: Option<String>,
    pub disposition: CleanupDisposition,
    pub proof: String,
}

/// The three outcomes used by the closeout inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupDisposition {
    /// Clean and proven landed by ancestry or patch equivalence.
    Removable,
    /// Contains local changes and must be preserved.
    PreserveDirty,
    /// Clean, but landing could not be proven from local Git evidence.
    RetainUnproven,
    /// An integration line an open task still targets (SPC-013 R-44), or a
    /// task branch holding an open claim (R-27).
    RetainLive,
}

impl CleanupDisposition {
    fn label(self) -> &'static str {
        match self {
            Self::Removable => "removable",
            Self::PreserveDirty => "preserve-dirty",
            Self::RetainUnproven => "retain-unproven",
            Self::RetainLive => "retain-live",
        }
    }
}

/// In-flight work, summarized from the workgraph store.
#[derive(Debug, Clone, Default)]
pub struct WorkSummary {
    /// Epic counts keyed by status string.
    pub epics_by_status: BTreeMap<String, usize>,
    /// Task counts keyed by status string.
    pub tasks_by_status: BTreeMap<String, usize>,
    /// `"<format_id> <title>"` for epics currently in progress.
    pub active_epics: Vec<String>,
    /// `"<format_id> <title>"` for tasks currently in progress.
    pub active_tasks: Vec<String>,
}

/// One epic under a capability, with its open/total task counts rolled up
/// from the epic ↔ task link.
#[derive(Debug, Clone)]
pub struct EpicDelivery {
    /// Epic format id (`EPC-###`) as referenced by the capability.
    pub format_id: String,
    pub title: String,
    /// Epic status string as written.
    pub status: String,
    /// Tasks not yet `complete` or `cancelled`.
    pub open_tasks: usize,
    /// All tasks linked to this epic.
    pub total_tasks: usize,
    /// Up to a few next actionable tasks (`todo`/`in_progress`), formatted
    /// `"<format_id> <title>"`.
    pub next_tasks: Vec<String>,
}

/// A capability's delivery rollup: the epics that build it and, transitively,
/// their open tasks. Generated purely from `capability.epics[]` → epic →
/// `task.epic_id`; never stored.
#[derive(Debug, Clone)]
pub struct CapabilityDelivery {
    /// Capability id (`CAP-###`).
    pub id: String,
    pub name: String,
    /// Capability status string as written.
    pub status: String,
    /// Epics referenced by the capability that resolve to a record.
    pub epics: Vec<EpicDelivery>,
    /// Epic ids the capability names that have no matching epic record — a
    /// dangling link surfaced rather than silently dropped.
    pub missing_epics: Vec<String>,
}

/// The complete generated view.
#[derive(Debug)]
pub struct StatusView {
    /// Current branch; `None` outside a git repo or on unborn HEAD.
    pub branch: Option<String>,
    pub worktrees: Vec<WorktreeInfo>,
    /// Local target ref used for cleanup proof, when available.
    pub cleanup_target: Option<String>,
    /// Linked worktrees and unattached local branches that need closeout.
    pub cleanup: Vec<CleanupInfo>,
    /// `None` when the project-management tier is absent.
    pub work: Option<WorkSummary>,
    /// Derived task states from the readiness core (SPC-013 R-27); `None`
    /// when durable work tracking is off or the refs cannot be read.
    pub derived: Option<Backlog>,
    /// `None` when `docs/capabilities.md` is absent.
    pub capabilities: Option<Vec<CapabilityEntry>>,
    /// Per-capability delivery rollup. `None` when either the registry or the
    /// project-management tier is absent (the view needs both links).
    pub delivery: Option<Vec<CapabilityDelivery>>,
    /// Open operator feedback items, in total and by topic; `None` when the
    /// project keeps no `project-management/feedback/` directory.
    pub feedback: Option<(usize, Vec<(String, usize)>)>,
    /// The estimates line, only where `.codeflow/estimate.json` exists.
    pub estimates: Option<String>,
    /// Tier/degradation notes (absent layers, parse problems).
    pub notes: Vec<String>,
}

/// Collect the status view for a repository root. Read-only; works at any
/// tier — absent layers are reported in `notes`.
#[must_use]
pub fn collect_status(repo_root: &Path) -> StatusView {
    let _judgment = history::judgment();
    let mut notes = Vec::new();

    let (branch, worktrees, cleanup_target, cleanup) =
        if let Ok(repo) = git2::Repository::open(repo_root) {
            // Named first: a refused ref is what makes the branch below read
            // as none and a worktree as detached. Refs only: opening every
            // tracked file on each run belongs to `doctor`.
            notes.extend(crate::git::unreadable::scan_refs(&repo).report_lines());
            let branch = repo.head().ok().map(|h| {
                crate::git::name::reference_shorthand(&h)
                    .display()
                    .to_string()
            });
            let worktrees = match list_worktrees(&repo) {
                Ok(worktrees) => worktrees,
                Err(error) => {
                    notes.push(format!("cannot read linked worktrees: {error}"));
                    Vec::new()
                }
            };
            let target = match cleanup_target(&repo) {
                Ok(target) => target,
                Err(error) => {
                    notes.push(format!("cannot read cleanup target: {error}"));
                    None
                }
            };
            let cleanup = collect_cleanup(repo_root, &repo, target.as_ref());
            (
                branch,
                worktrees,
                target
                    .as_ref()
                    .map(|item| crate::git::display_text(&item.name)),
                cleanup,
            )
        } else {
            notes.push("not a git repository — branch/worktree state unavailable".to_string());
            (None, Vec::new(), None, Vec::new())
        };

    let work = collect_work(repo_root, &mut notes);
    let derived = match durable_work_tracking_enabled(repo_root) {
        Ok(true) => match readiness::backlog_to_show(repo_root) {
            Ok(backlog) => {
                // The same list as `work next`: a record it left out is
                // counted in one line (TSK-1838).
                notes.extend(backlog.skipped_line());
                Some(backlog)
            }
            Err(error) => {
                notes.push(format!("derived task states unavailable: {error}"));
                None
            }
        },
        _ => None,
    };
    let capabilities = collect_capabilities(repo_root, &mut notes);
    let delivery = collect_delivery(repo_root, capabilities.as_deref());
    let completed = work
        .as_ref()
        .and_then(|work| work.tasks_by_status.get("complete").copied())
        .unwrap_or(0);
    let estimates = crate::estimate::adoption::status_line(repo_root, completed);

    StatusView {
        branch,
        worktrees,
        cleanup_target,
        cleanup,
        work,
        derived,
        capabilities,
        delivery,
        feedback: crate::feedback::open_summary(repo_root),
        estimates,
        notes,
    }
}

#[derive(Debug)]
struct CleanupTarget {
    name: String,
    oid: git2::Oid,
}

fn cleanup_target(repo: &git2::Repository) -> Result<Option<CleanupTarget>, String> {
    let mut names = Vec::new();
    match repo.find_reference("refs/remotes/origin/HEAD") {
        Ok(head) => {
            if let Some(bytes) = head.symbolic_target_bytes() {
                names.push(
                    std::str::from_utf8(bytes)
                        .map_err(|error| format!("default branch is not valid UTF-8: {error}"))?
                        .to_string(),
                );
            }
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    names.extend(
        [
            "refs/remotes/origin/main",
            "refs/remotes/origin/master",
            "refs/heads/main",
            "refs/heads/master",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    for name in names {
        let reference = match repo.find_reference(&name) {
            Ok(reference) => reference,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let oid = reference
            .peel_to_commit()
            .map_err(|error| error.to_string())?
            .id();
        return Ok(Some(CleanupTarget {
            name: display_ref(&name),
            oid,
        }));
    }
    Ok(None)
}

fn display_ref(name: &str) -> String {
    name.strip_prefix("refs/remotes/")
        .or_else(|| name.strip_prefix("refs/heads/"))
        .unwrap_or(name)
        .to_string()
}

fn collect_cleanup(
    repo_root: &Path,
    repo: &git2::Repository,
    target: Option<&CleanupTarget>,
) -> Vec<CleanupInfo> {
    let mut out = Vec::new();
    let mut checked_out = std::collections::BTreeSet::new();
    if let Ok(head) = repo.head() {
        checked_out.insert(crate::git::name::reference_shorthand(&head));
    }

    {
        let linked = match crate::git::linked_worktrees(repo) {
            Ok(linked) => linked,
            Err(error) => {
                out.push(CleanupInfo {
                    kind: "worktree".into(),
                    name: GitName::from_text("unproven inventory"),
                    path: None,
                    disposition: CleanupDisposition::RetainUnproven,
                    proof: format!("cannot read linked worktrees: {error}"),
                });
                return out;
            }
        };
        for linked in linked {
            let name = &linked.name;
            let path = linked.path.as_path();
            let Ok(worktree_repo) = git2::Repository::open(path) else {
                out.push(CleanupInfo {
                    kind: "worktree".to_string(),
                    name: name.clone(),
                    path: Some(path.display().to_string()),
                    disposition: CleanupDisposition::RetainUnproven,
                    proof: "worktree state unavailable".to_string(),
                });
                continue;
            };
            let head = worktree_repo.head().ok();
            let branch = head.as_ref().map(crate::git::name::reference_shorthand);
            if let Some(branch) = &branch {
                checked_out.insert(branch.clone());
            }
            let oid = head.as_ref().and_then(git2::Reference::target);
            let (dirty, only_refused) = working_state(path);
            let (disposition, mut proof) = classify_cleanup(
                repo_root,
                repo,
                oid,
                // Advice only: a branch that is not valid UTF-8 has no landing
                // proof by name, so it is classified as unproven.
                branch.as_ref().and_then(|b| b.rule_text().ok()),
                target,
                dirty,
            );
            // The worktree stays preserved, since its changes cannot be ruled
            // out; only the stated reason is corrected.
            if only_refused {
                proof = "tracked files this process cannot read, so local changes cannot be ruled out; `codeflow doctor --check repo-integrity` in that worktree names them".to_string();
            }
            out.push(CleanupInfo {
                kind: "worktree".to_string(),
                name: branch.unwrap_or_else(|| name.joined(b" (detached)")),
                path: Some(path.display().to_string()),
                disposition,
                proof,
            });
        }
    }

    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for item in branches.flatten() {
            let (branch, _) = item;
            // OS text rule (issue 79): a branch whose name is not valid UTF-8
            // is left out of the cleanup advice. Leaving it out keeps it, and
            // advice only ever offers a removal, so nothing is lost.
            let Ok(exact) = crate::git::name::branch_name(&branch) else {
                continue;
            };
            if checked_out.contains(&exact) {
                continue;
            }
            let Ok(name) = exact.rule_text() else {
                continue;
            };
            if target_matches_branch(target, name) {
                continue;
            }
            let oid = branch.get().peel_to_commit().ok().map(|commit| commit.id());
            let (disposition, proof) =
                classify_cleanup(repo_root, repo, oid, Some(name), target, Some(false));
            out.push(CleanupInfo {
                kind: "branch".to_string(),
                name: exact.clone(),
                path: None,
                disposition,
                proof,
            });
        }
    }

    sort_cleanup(&mut out);
    out
}

/// Candidates by kind, then name with ids read as numbers (a branch for
/// TSK-999 before one for TSK-1000).
fn sort_cleanup(items: &mut [CleanupInfo]) {
    items.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| crate::ids::compare_id_bytes(left.name.bytes(), right.name.bytes()))
    });
}

fn target_matches_branch(target: Option<&CleanupTarget>, branch: &str) -> bool {
    target.is_some_and(|item| {
        item.name == branch
            || item
                .name
                .strip_prefix("origin/")
                .is_some_and(|name| name == branch)
    })
}

fn classify_cleanup(
    repo_root: &Path,
    repo: &git2::Repository,
    oid: Option<git2::Oid>,
    branch: Option<&str>,
    target: Option<&CleanupTarget>,
    dirty: Option<bool>,
) -> (CleanupDisposition, String) {
    match dirty {
        Some(true) => {
            return (
                CleanupDisposition::PreserveDirty,
                "local changes present".to_string(),
            );
        }
        None => {
            return (
                CleanupDisposition::RetainUnproven,
                "working state unavailable".to_string(),
            );
        }
        Some(false) => {}
    }

    if branch.is_some_and(|name| readiness::is_live_integration_line(repo_root, name)) {
        return (
            CleanupDisposition::RetainLive,
            "live integration line: an open task targets it".to_string(),
        );
    }
    let (Some(oid), Some(target)) = (oid, target) else {
        return (
            CleanupDisposition::RetainUnproven,
            "landing target or revision unavailable".to_string(),
        );
    };
    // The remote names its default branch, which messages show escaped.
    let shown = crate::git::display_text(&target.name);
    if branch.is_some_and(|name| readiness::is_open_claim(repo_root, repo, name, oid, target.oid)) {
        return (
            CleanupDisposition::RetainLive,
            format!("open claim: nothing of it has landed in {shown}"),
        );
    }
    if let Err(error) = history::check(repo) {
        return (CleanupDisposition::RetainUnproven, error.to_string());
    }
    if oid == target.oid || history::descendant_of(repo, target.oid, oid).unwrap_or(false) {
        return (
            CleanupDisposition::Removable,
            format!("landed by ancestry in {shown}"),
        );
    }
    if branch.is_some_and(|name| patch_equivalent(repo_root, &target.name, name)) {
        return (
            CleanupDisposition::Removable,
            format!("patch-equivalent in {shown}"),
        );
    }
    (
        CleanupDisposition::RetainUnproven,
        format!("not proven landed in {shown}"),
    )
}

/// Whether a checkout is dirty (`None` when unknown), and whether every path
/// behind that is a file this process is refused. A sandbox that refuses a
/// tracked file by name makes libgit2 count it as changed. Only the reported
/// paths are read, and the check stops at the first one that is not refused.
fn working_state(path: &Path) -> (Option<bool>, bool) {
    let Ok(repo) = git2::Repository::open(path) else {
        return (None, false);
    };
    let mut options = git2::StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        // Unset, libgit2 2.0 may rewrite the index of the worktree it reads;
        // the cleanup inventory is read-only.
        .update_index(false);
    let Ok(statuses) = repo.statuses(Some(&mut options)) else {
        return (None, false);
    };
    let only_refused = !statuses.is_empty()
        && repo.workdir().is_some_and(|workdir| {
            statuses
                .iter()
                .all(|entry| crate::git::unreadable::is_refused(workdir, entry.path_bytes()))
        });
    (Some(!statuses.is_empty()), only_refused)
}

fn patch_equivalent(repo_root: &Path, target: &str, branch: &str) -> bool {
    readiness::cherry_landed(repo_root, target, branch)
}

fn list_worktrees(repo: &git2::Repository) -> Result<Vec<WorktreeInfo>, String> {
    let mut out = Vec::new();
    for linked in crate::git::linked_worktrees(repo)? {
        out.push(WorktreeInfo {
            name: linked.name.to_string(),
            path: linked.path.display().to_string(),
        });
    }
    Ok(out)
}

fn collect_work(repo_root: &Path, notes: &mut Vec<String>) -> Option<WorkSummary> {
    let pm = repo_root.join("project-management");
    if !pm.is_dir() && !crate::workgraph::layout::records_folder_is_linked(&pm) {
        notes.push(
            "project-management/ absent — durable work tracking not enabled at this tier"
                .to_string(),
        );
        return None;
    }
    let store = match MarkdownStore::new(&pm) {
        Ok(s) => s,
        Err(e) => {
            notes.push(format!("project-management/ unreadable: {e}"));
            return None;
        }
    };

    let mut summary = WorkSummary::default();

    match store.list_epics(EpicFilter::default()) {
        Ok(epics) => {
            for epic in epics {
                let status = epic.status.to_string();
                *summary.epics_by_status.entry(status.clone()).or_insert(0) += 1;
                if status == "in_progress" {
                    summary
                        .active_epics
                        .push(format!("{} {}", epic.format_id, epic.title));
                }
            }
        }
        Err(e) => notes.push(format!("epics unreadable: {e}")),
    }

    match store.list_tasks(TaskFilter::default()) {
        Ok(tasks) => {
            for task in tasks {
                let status = task.status.to_string();
                *summary.tasks_by_status.entry(status.clone()).or_insert(0) += 1;
                if status == "in_progress" {
                    summary
                        .active_tasks
                        .push(format!("{} {}", task.format_id, task.title));
                }
            }
        }
        Err(e) => notes.push(format!("tasks unreadable: {e}")),
    }

    Some(summary)
}

fn collect_capabilities(repo_root: &Path, notes: &mut Vec<String>) -> Option<Vec<CapabilityEntry>> {
    let path = repo_root.join("docs/capabilities.md");
    let Ok(content) = std::fs::read_to_string(&path) else {
        notes.push("docs/capabilities.md absent — capability registry not present".to_string());
        return None;
    };
    let (entries, issues) = parse_capabilities(&content);
    for issue in issues {
        notes.push(format!(
            "docs/capabilities.md:{}: {}",
            issue.line, issue.message
        ));
    }
    Some(entries)
}

/// Roll up capability delivery from the existing links: each capability's
/// `epics[]` (by `EPC-###` format id) → epic record → tasks (by
/// `task.epic_id`, the epic's internal id). Read-only and generated; needs
/// both the registry and the project-management tier, so returns `None` when
/// either is absent (their absence is already noted by the other collectors).
fn collect_delivery(
    repo_root: &Path,
    capabilities: Option<&[CapabilityEntry]>,
) -> Option<Vec<CapabilityDelivery>> {
    let capabilities = capabilities?;
    let pm = repo_root.join("project-management");
    if !pm.is_dir() {
        return None;
    }
    let store = MarkdownStore::new(&pm).ok()?;
    let epics = store.list_epics(EpicFilter::default()).ok()?;
    let tasks = store.list_tasks(TaskFilter::default()).ok()?;

    // Capabilities reference epics by format id; tasks reference their epic by
    // its internal id. Index both so the join is a lookup, not a scan.
    let epic_by_format: BTreeMap<&str, &Epic> =
        epics.iter().map(|e| (e.format_id.as_str(), e)).collect();
    let mut tasks_by_epic: BTreeMap<&str, Vec<&Task>> = BTreeMap::new();
    for task in &tasks {
        if let Some(epic_id) = task.epic_id.as_deref() {
            tasks_by_epic.entry(epic_id).or_default().push(task);
        }
    }

    let rollup = capabilities
        .iter()
        .map(|cap| {
            let mut epic_deliveries = Vec::new();
            let mut missing_epics = Vec::new();
            for epic_fid in &cap.epics {
                let Some(epic) = epic_by_format.get(epic_fid.as_str()) else {
                    missing_epics.push(epic_fid.clone());
                    continue;
                };
                let epic_tasks: &[&Task] = tasks_by_epic
                    .get(epic.id.as_str())
                    .map_or(&[], Vec::as_slice);
                let open_tasks = epic_tasks
                    .iter()
                    .filter(|t| !matches!(t.status, TaskStatus::Complete | TaskStatus::Cancelled))
                    .count();
                let next_tasks = epic_tasks
                    .iter()
                    .filter(|t| matches!(t.status, TaskStatus::Todo | TaskStatus::InProgress))
                    .take(3)
                    .map(|t| format!("{} {}", t.format_id, t.title))
                    .collect();
                epic_deliveries.push(EpicDelivery {
                    format_id: epic.format_id.clone(),
                    title: epic.title.clone(),
                    status: epic.status.to_string(),
                    open_tasks,
                    total_tasks: epic_tasks.len(),
                    next_tasks,
                });
            }
            CapabilityDelivery {
                id: cap.id.clone(),
                name: cap.name.clone(),
                status: cap.status.clone(),
                epics: epic_deliveries,
                missing_epics,
            }
        })
        .collect();

    Some(rollup)
}

/// Render the view as the human-readable status report in plain form (zero
/// escape bytes).
///
/// With `capabilities_table`, every capability entry is listed; otherwise
/// only counts by status appear.
#[must_use]
pub fn render_status(view: &StatusView, capabilities_table: bool) -> crate::git::TextBlock {
    render_status_styled(view, capabilities_table, Style::Plain).to_text_block()
}

/// Render the status view with cf-ui signs, state words, and colours for
/// `style`. Untrusted values pass through `display_print` before assembly
/// (TSK-388).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render_status_styled(
    view: &StatusView,
    capabilities_table: bool,
    style: Style,
) -> StyledBlock {
    let mut out = StyledBlock::new();

    match &view.branch {
        Some(b) => {
            let _ = writeln!(out, "branch: {b}");
        }
        None => {
            let _ = writeln!(out, "branch: (none)");
        }
    }

    if view.worktrees.is_empty() {
        let _ = writeln!(out, "worktrees: none");
    } else {
        let _ = writeln!(out, "worktrees: {}", view.worktrees.len());
        for wt in &view.worktrees {
            // A path is a field: a line break in it is escaped (TSK-388).
            let _ = writeln!(
                out,
                "  {} -> {}",
                wt.name,
                crate::git::display_line(&wt.path)
            );
        }
    }

    render_cleanup(&mut out, view);

    render_work(&mut out, view, style);
    if let Some(backlog) = &view.derived {
        render_derived(&mut out, backlog, style);
    }
    if let Some((open, by_topic)) = &view.feedback {
        let topics = by_topic
            .iter()
            .map(|(topic, count)| format!("{topic} {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        if topics.is_empty() {
            let _ = writeln!(out, "feedback: {open} open");
        } else {
            let _ = writeln!(out, "feedback: {open} open ({topics})");
        }
    }

    match &view.capabilities {
        Some(entries) => {
            let mut by_status: BTreeMap<String, usize> = BTreeMap::new();
            for entry in entries {
                *by_status.entry(entry.status.clone()).or_insert(0) += 1;
            }
            if by_status.is_empty() {
                let _ = writeln!(out, "capabilities: 0");
            } else {
                out.line(|line| {
                    line.text(&format!("capabilities: {} (", entries.len()));
                    for (idx, (status, n)) in by_status.iter().enumerate() {
                        if idx > 0 {
                            line.text(", ");
                        }
                        line.token(&terminal::capability_token_for_count(status, *n, style));
                        line.text(&format!(" {n}"));
                    }
                    line.text(")");
                });
            }
            if capabilities_table {
                for entry in entries {
                    out.line(|line| {
                        line.text(&format!("  {}  ", entry.id));
                        line.token_padded(&terminal::capability_token(&entry.status, style), 18);
                        line.text(&format!(
                            "  {:<10}  {}  [{}]",
                            entry.area,
                            crate::git::display_message(&entry.name),
                            entry.verified_by.join(", ")
                        ));
                    });
                }
            }
        }
        None => {
            let _ = writeln!(out, "capabilities: (no registry)");
        }
    }

    if let Some(line) = &view.estimates {
        let _ = writeln!(out, "{line}");
    }

    for note in &view.notes {
        let _ = writeln!(out, "note: {}", crate::git::display_message(note));
    }

    out
}

/// The work summary, with each record title shown escaped (TSK-388).
fn render_work(out: &mut StyledBlock, view: &StatusView, style: Style) {
    match &view.work {
        Some(work) => {
            out.line(|line| {
                // What the record files say. The `tasks:` line below counts
                // what the branches and dependencies show, so the two can
                // give one word two numbers; the heading says which is which.
                // Uses `; ` rather than `·` so `inactive` (`·`) never collides.
                line.text("work (as recorded): epics ");
                line.append(&format_counts_styled(&work.epics_by_status, style));
                line.text("; tasks ");
                line.append(&format_counts_styled(&work.tasks_by_status, style));
            });
            let in_progress = terminal::record_token("in_progress", style);
            for epic in &work.active_epics {
                out.line(|line| {
                    line.text("  ");
                    line.token(&in_progress);
                    line.text(&format!(" (epic): {}", crate::git::display_message(epic)));
                });
            }
            for task in &work.active_tasks {
                out.line(|line| {
                    line.text("  ");
                    line.token(&in_progress);
                    line.text(&format!(" (task): {}", crate::git::display_message(task)));
                });
            }
        }
        None => {
            let _ = writeln!(out, "work: (no project-management tier)");
        }
    }
}

fn render_derived(out: &mut StyledBlock, backlog: &Backlog, style: Style) {
    out.line(|line| {
        line.text("tasks: ");
        line.append(&backlog.counts_line_styled(style));
    });
    let _ = writeln!(out, "  {}", backlog.snapshot_line());
    for entry in backlog.in_state(State::Active) {
        out.line(|line| {
            line.text("  ");
            line.token(&entry.state.token(style));
            line.text(&format!(
                ": {} {} ({})",
                entry.task_id,
                crate::git::display_message(&entry.title),
                shown_branches(&entry.branches)
            ));
        });
    }
    for entry in backlog.in_state(State::Ready) {
        out.line(|line| {
            line.text("  ");
            line.token(&entry.state.token(style));
            line.text(&format!(
                ": {} {}",
                entry.task_id,
                crate::git::display_message(&entry.title)
            ));
        });
    }
    for entry in backlog.in_state(State::Landed) {
        out.line(|line| {
            line.text("  ");
            line.token(&entry.state.token(style));
            line.text(&format!(
                ": {} {} ({}; run `{}`)",
                entry.task_id,
                crate::git::display_message(&entry.title),
                shown_branches(&entry.landed_branches),
                readiness::landed_status_command(&entry.task_id)
            ));
        });
    }
    // A Blocker or an invalid record outranks a claim; the branch stays shown.
    for state in [State::Blocked, State::Invalid] {
        for entry in backlog
            .in_state(state)
            .filter(|entry| !entry.branches.is_empty())
        {
            out.line(|line| {
                line.text("  ");
                line.token(&state.token(style));
                line.text(&format!(
                    ": {} ({}; {})",
                    entry.task_id,
                    crate::git::display_message(&entry.reason),
                    shown_branches(&entry.branches)
                ));
            });
        }
    }
    for (task_id, branches) in crate::ids::sorted_by_id(&backlog.conflicts) {
        let _ = writeln!(
            out,
            "  conflict: {task_id} is carried by {} (claims are advisory; settle one owner)",
            shown_branches(branches)
        );
    }
    for branch in &backlog.landed {
        // In display form already, as the backlog holds it.
        let _ = writeln!(out, "  merged branch: {branch}");
    }
    for (epic, progress) in crate::ids::sorted_by_id(&backlog.epics) {
        let done_tok = terminal::record_token_for_count("complete", progress.complete, style);
        let cancelled_tok =
            terminal::record_token_for_count("cancelled", progress.cancelled, style);
        out.line(|line| {
            line.text(&format!(
                "  epic {epic}: {}/{} ",
                progress.complete, progress.total
            ));
            line.token(&done_tok);
            line.text(&format!(", {} ", progress.cancelled));
            line.token(&cancelled_tok);
        });
    }
}

/// Branch names as status shows them, comma separated. The backlog holds
/// them in display form already (`GitName::display`), so they are joined
/// as they are; escaping them again would double each backslash.
fn shown_branches(branches: &[String]) -> String {
    branches.join(", ")
}

fn render_cleanup(out: &mut StyledBlock, view: &StatusView) {
    match &view.cleanup_target {
        Some(target) if view.cleanup.is_empty() => {
            let _ = writeln!(out, "cleanup: none (target {target})");
        }
        Some(target) => {
            let _ = writeln!(
                out,
                "cleanup: {} candidate(s) against {target}",
                view.cleanup.len()
            );
            for item in &view.cleanup {
                let path = item
                    .path
                    .as_deref()
                    .map(|path| format!(" -> {}", crate::git::display_line(path)))
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "  {} {} {}{} ({})",
                    item.disposition.label(),
                    item.kind,
                    // A branch name can hold any character git accepts.
                    item.name.display(),
                    path,
                    item.proof
                );
            }
        }
        None if !view.cleanup.is_empty() => {
            let _ = writeln!(
                out,
                "cleanup: {} candidate(s); landing target unavailable",
                view.cleanup.len()
            );
            for item in &view.cleanup {
                let _ = writeln!(
                    out,
                    "  {} {} {} ({})",
                    item.disposition.label(),
                    item.kind,
                    // A branch name can hold any character git accepts.
                    item.name.display(),
                    item.proof
                );
            }
        }
        None => {
            let _ = writeln!(out, "cleanup: unavailable");
        }
    }
}

/// Render the capability-delivery rollup in plain form (zero escape bytes).
#[must_use]
pub fn render_delivery(view: &StatusView) -> crate::git::TextBlock {
    render_delivery_styled(view, Style::Plain).to_text_block()
}

/// Render the capability-delivery rollup with cf-ui signs, state words, and
/// colours for `style`.
#[must_use]
pub fn render_delivery_styled(view: &StatusView, style: Style) -> StyledBlock {
    let mut out = StyledBlock::new();
    match &view.delivery {
        Some(caps) if !caps.is_empty() => {
            let _ = writeln!(out, "capability delivery:");
            for cap in caps {
                out.line(|line| {
                    line.text(&format!("  {}  ", cap.id));
                    line.token_padded(&terminal::capability_token(&cap.status, style), 18);
                    line.text(&format!("  {}", crate::git::display_message(&cap.name)));
                });
                if cap.epics.is_empty() && cap.missing_epics.is_empty() {
                    let _ = writeln!(out, "    (no epics linked)");
                }
                for epic in &cap.epics {
                    out.line(|line| {
                        line.text(&format!(
                            "    {} {}  [",
                            epic.format_id,
                            crate::git::display_message(&epic.title)
                        ));
                        line.token(&terminal::record_token(&epic.status, style));
                        line.text(&format!(
                            "]  tasks {}/{} open",
                            epic.open_tasks, epic.total_tasks
                        ));
                    });
                    for task in &epic.next_tasks {
                        let _ = writeln!(out, "      next: {}", crate::git::display_message(task));
                    }
                }
                for missing in &cap.missing_epics {
                    let _ = writeln!(out, "    {missing} (no epic record)");
                }
            }
        }
        Some(_) => {
            let _ = writeln!(out, "capability delivery: (no capabilities in registry)");
        }
        None => {
            let _ = writeln!(
                out,
                "capability delivery: (unavailable: needs both the registry and project-management tier)"
            );
        }
    }
    out
}

fn format_counts_styled(counts: &BTreeMap<String, usize>, style: Style) -> Line {
    let mut line = Line::new();
    if counts.is_empty() {
        line.text("0");
        return line;
    }
    let total: usize = counts.values().sum();
    line.text(&format!("{total} ("));
    for (idx, (status, n)) in counts.iter().enumerate() {
        if idx > 0 {
            line.text(", ");
        }
        line.token(&terminal::record_token_for_count(status, *n, style));
        line.text(&format!(" {n}"));
    }
    line.text(")");
    line
}

#[cfg(test)]
fn format_counts(counts: &BTreeMap<String, usize>) -> String {
    format_counts_styled(counts, Style::Plain).into_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Epic, EpicStatus, Task, TaskStatus};

    #[test]
    fn cleanup_candidates_order_by_id_number_past_three_digits() {
        let branch = |name: &str| CleanupInfo {
            kind: "branch".to_string(),
            name: crate::git::GitName::from_text(name),
            path: None,
            disposition: CleanupDisposition::Removable,
            proof: String::new(),
        };
        let mut items = vec![
            branch("task/TSK-10000-c"),
            branch("task/TSK-1000-b"),
            branch("task/TSK-999-a"),
        ];
        sort_cleanup(&mut items);
        let names: Vec<String> = items.iter().map(|i| i.name.display().to_string()).collect();
        assert_eq!(
            names,
            ["task/TSK-999-a", "task/TSK-1000-b", "task/TSK-10000-c"]
        );
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = crate::git::command()
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .current_dir(dir)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// An unchanged file whose time differs from the one the index recorded:
    /// reading the state of the checkout leaves its index as it was.
    #[test]
    fn the_state_of_a_checkout_is_read_without_writing_its_index() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "docs: a"]);
        let index = root.join(".git/index");
        let state = || {
            (
                std::fs::metadata(&index).unwrap().modified().unwrap(),
                std::fs::read(&index).unwrap(),
            )
        };
        let time = state().0 - std::time::Duration::from_secs(2);
        for path in [index.clone(), root.join("a.txt")] {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let before = state();
        assert_eq!(working_state(root), (Some(false), false));
        assert!(before == state(), "the index was written");
    }

    /// Review finding on issue 79: an `origin/HEAD` that names a branch whose
    /// name is not valid UTF-8 fell back to `main`, so cleanup advice proved
    /// landing against the wrong branch. No target is named instead.
    #[test]
    fn a_default_branch_that_is_not_utf8_names_no_cleanup_target() {
        let dir = tempfile::tempdir().unwrap();
        let repo = crate::git::repo_with_refs(
            dir.path(),
            &[b"refs/heads/main", b"refs/remotes/origin/release/caf\xe9"],
        );
        assert!(
            cleanup_target(&repo).unwrap().is_some(),
            "main is the fallback"
        );
        let origin = dir.path().join(".git/refs/remotes/origin");
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::write(
            origin.join("HEAD"),
            b"ref: refs/remotes/origin/release/caf\xe9\n",
        )
        .unwrap();
        assert!(cleanup_target(&repo).is_err());
    }

    /// TSK-388: `origin/HEAD` names the branch the remote calls its default,
    /// which can hold a control character that git accepts (the C1 CSI
    /// here). Status shows it escaped; an ordinary name is unchanged.
    #[test]
    fn the_cleanup_target_shows_the_remote_default_branch_escaped() {
        for (name, shown) in [("ev\u{9b}31mil", "ev\\x9b31mil"), ("trunk", "trunk")] {
            let dir = tempfile::tempdir().unwrap();
            init_repo(dir.path());
            git(dir.path(), &["branch", "feat/landed"]);
            let tracking = format!("refs/remotes/origin/{name}");
            git(dir.path(), &["update-ref", &tracking, "HEAD"]);
            git(
                dir.path(),
                &["symbolic-ref", "refs/remotes/origin/HEAD", &tracking],
            );
            let view = collect_status(dir.path());
            assert_eq!(
                view.cleanup_target.as_deref(),
                Some(format!("origin/{shown}").as_str())
            );
            let landed = view
                .cleanup
                .iter()
                .find(|item| item.name == GitName::from_text("feat/landed"))
                .unwrap();
            assert_eq!(
                landed.proof,
                format!("landed by ancestry in origin/{shown}")
            );
        }
    }

    /// TSK-388 round 1 (Grok F-1, F-2): a local branch can carry a name a
    /// remote chose, holding a character git accepts that a terminal acts
    /// on. Status names each cleanup candidate and the checked-out branch
    /// escaped.
    #[test]
    fn status_names_cleanup_candidates_and_the_branch_escaped() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let names = [
            ("ev\u{9b}2Jil", "ev\\x9b2Jil"),
            ("ev\u{2028}il", "ev\\u{2028}il"),
            ("ev\u{202e}lim", "ev\\u{202e}lim"),
        ];
        for (name, _) in names {
            git(dir.path(), &["branch", name]);
        }
        git(dir.path(), &["switch", "-q", "-c", "ev\u{202e}head"]);
        let printed = render_status(&collect_status(dir.path()), false);
        for (_, shown) in names {
            assert!(printed.contains(&format!("branch {shown} ")), "{printed:?}");
        }
        assert!(printed.contains("branch: ev\\u{202e}head"), "{printed:?}");
        assert!(
            !printed.contains(['\u{9b}', '\u{2028}', '\u{202e}']),
            "{printed:?}"
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "hello\n").unwrap();
        git(dir, &["add", "README.md"]);
        git(dir, &["commit", "-m", "chore: initial commit"]);
    }

    fn task_fixture(
        _legacy_id: &str,
        format_id: &str,
        epic_id: &str,
        title: &str,
        status: TaskStatus,
    ) -> Task {
        Task {
            id: format_id.into(),
            format_id: format_id.into(),
            epic_id: Some(epic_id.into()),
            standalone_reason: None,
            specs: vec![],
            title: title.into(),
            description: None,
            status,
            work_type: "feat".into(),
            estimate: None,
            acceptance: vec![],
            tests: vec![],
            depends_on: vec![],
            integration_target: None,
            branch: None,
            pr_number: None,
            created_at: "2026-07-05T00:00:00Z".into(),
            updated_at: "2026-07-05T00:00:00Z".into(),
            started_at: None,
            completed_at: None,
        }
    }

    /// The Windows form of issue 94: an empty or dangling junction at
    /// `project-management` is named, never reported absent, and nothing
    /// is created where it points.
    #[cfg(windows)]
    #[test]
    fn a_junction_at_project_management_is_named_not_absent() {
        for dangling in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let target = outside.path().join("pm");
            std::fs::create_dir(&target).unwrap();
            let pm = dir.path().join("project-management");
            std::fs::create_dir(&pm).unwrap();
            let redirect =
                crate::bounded_file::confined::windows::tests::junction(&pm, &target).unwrap();
            if dangling {
                std::fs::remove_dir(&target).unwrap();
            }
            let mut notes = Vec::new();
            assert!(collect_work(dir.path(), &mut notes).is_none());
            assert!(
                notes
                    .iter()
                    .any(|note| note.starts_with("project-management/ unreadable:")
                        && note.contains("project-management is a symbolic link")),
                "dangling {dangling}: {notes:?}"
            );
            if dangling {
                assert!(!target.exists());
            } else {
                assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
            }
            drop(redirect);
        }
    }

    #[test]
    fn minimal_tier_is_graceful_with_notes() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());

        let view = collect_status(dir.path());
        assert_eq!(view.branch.as_deref(), Some("main"));
        assert!(view.work.is_none());
        assert!(view.capabilities.is_none());
        assert!(
            view.notes.iter().any(|n| n.contains("project-management")),
            "notes: {:?}",
            view.notes
        );
        assert!(
            view.notes.iter().any(|n| n.contains("capabilities.md")),
            "notes: {:?}",
            view.notes
        );

        let rendered = render_status(&view, false);
        assert!(rendered.contains("branch: main"));
        assert!(rendered.contains("(no project-management tier)"));
        assert!(rendered.contains("(no registry)"));
    }

    #[test]
    fn feedback_and_estimates_lines_show_together_and_each_alone() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());

        // Neither feature in use: neither line appears.
        let rendered = render_status(&collect_status(dir.path()), false);
        assert!(!rendered.contains("feedback:"), "{rendered:?}");
        assert!(!rendered.contains("estimates:"), "{rendered:?}");

        // Estimates alone.
        std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            dir.path().join(".codeflow/estimate.json"),
            "{\"schema_version\": 1, \"status\": \"declined\"}\n",
        )
        .unwrap();
        let rendered = render_status(&collect_status(dir.path()), false);
        assert!(rendered.contains("estimates: declined"), "{rendered:?}");
        assert!(!rendered.contains("feedback:"), "{rendered:?}");

        // Both: each keeps its own line.
        std::fs::create_dir_all(dir.path().join("project-management/feedback")).unwrap();
        let view = collect_status(dir.path());
        assert_eq!(view.feedback, Some((0, Vec::new())));
        assert_eq!(view.estimates.as_deref(), Some("estimates: declined"));
        let rendered = render_status(&view, false);
        assert!(rendered.contains("feedback: 0 open\n"), "{rendered:?}");
        assert!(rendered.contains("estimates: declined\n"), "{rendered:?}");

        // Feedback alone.
        std::fs::remove_file(dir.path().join(".codeflow/estimate.json")).unwrap();
        let rendered = render_status(&collect_status(dir.path()), false);
        assert!(rendered.contains("feedback: 0 open\n"), "{rendered:?}");
        assert!(!rendered.contains("estimates:"), "{rendered:?}");
    }

    #[test]
    fn non_repo_directory_is_graceful() {
        let dir = tempfile::tempdir().unwrap();
        let view = collect_status(dir.path());
        assert!(view.branch.is_none());
        assert!(
            view.notes
                .iter()
                .any(|n| n.contains("not a git repository")),
            "notes: {:?}",
            view.notes
        );
    }

    #[test]
    fn full_tier_counts_work_and_capabilities() {
        use crate::models::{Epic, EpicStatus, Task, TaskStatus};

        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());

        // Workgraph records via the production store.
        let store = MarkdownStore::new(dir.path().join("project-management")).unwrap();
        store
            .create_epic(&Epic {
                id: "EPC-001".into(),
                format_id: "EPC-001".into(),
                title: "Build the flow".into(),
                summary: None,
                status: EpicStatus::InProgress,
                work_type: "feat".into(),
                pr_number: None,
                created_at: "2026-06-11T00:00:00Z".into(),
                updated_at: "2026-06-11T00:00:00Z".into(),
            })
            .unwrap();
        store
            .create_task(&Task {
                id: "TSK-001-001".into(),
                format_id: "TSK-001-001".into(),
                epic_id: Some("EPC-001".into()),
                standalone_reason: None,
                specs: vec![],
                title: "Wire the CLI".into(),
                description: None,
                status: TaskStatus::Todo,
                work_type: "feat".into(),
                estimate: None,
                acceptance: vec![],
                tests: vec![],
                depends_on: vec![],
                integration_target: None,
                branch: None,
                pr_number: None,
                created_at: "2026-06-11T00:00:00Z".into(),
                updated_at: "2026-06-11T00:00:00Z".into(),
                started_at: None,
                completed_at: None,
            })
            .unwrap();

        // Capability registry.
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(
            dir.path().join("docs/capabilities.md"),
            "# caps\n\n```yaml\nid: CAP-001\nname: integrate flow\narea: engine\nstatus: building\nverified_by: []\nepics: [EPC-001]\nadrs: []\n```\n",
        )
        .unwrap();

        let view = collect_status(dir.path());
        let work = view.work.as_ref().expect("work tier present");
        assert_eq!(work.epics_by_status.get("in_progress"), Some(&1));
        assert_eq!(work.tasks_by_status.get("todo"), Some(&1));
        assert_eq!(work.active_epics, vec!["EPC-001 Build the flow"]);
        assert!(work.active_tasks.is_empty());

        let caps = view.capabilities.as_ref().expect("registry present");
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].id, "CAP-001");

        let rendered = render_status(&view, true);
        assert!(rendered.contains("~ In progress (epic): EPC-001 Build the flow"));
        assert!(rendered.contains("capabilities: 1 (~ building 1)"));
        assert!(rendered.contains("CAP-001"));
        assert!(rendered.contains("integrate flow"));
    }

    #[test]
    fn trimmed_records_without_priority_are_counted() {
        // Records authored from the trimmed templates omit priority (and, for
        // tasks, estimate/acceptance/tests). They must still parse and be
        // counted by status — not silently skipped by the store as unreadable,
        // which would undercount in-flight work.
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("project-management");
        std::fs::create_dir_all(pm.join("epics")).unwrap();
        std::fs::create_dir_all(pm.join("tasks")).unwrap();

        std::fs::write(
            pm.join("epics/EPC-060.md"),
            "---\nid: epic-060\nformat_id: EPC-060\ntitle: Trimmed epic\nstatus: in_progress\nwork_type: feat\ncreated_at: 2026-07-05T00:00:00Z\nupdated_at: 2026-07-05T00:00:00Z\n---\n## Summary\nTrimmed.\n",
        )
        .unwrap();
        std::fs::write(
            pm.join("tasks/TSK-060-001.md"),
            "---\nid: task-060-001\nformat_id: TSK-060-001\nepic_id: epic-060\ntitle: Trimmed task\nstatus: todo\nwork_type: feat\ncreated_at: 2026-07-05T00:00:00Z\nupdated_at: 2026-07-05T00:00:00Z\n---\n## Description\nTrimmed.\n\n## Acceptance Criteria\n\n- [ ]\n",
        )
        .unwrap();

        let view = collect_status(dir.path());
        let work = view.work.as_ref().expect("work tier present");
        assert_eq!(
            work.epics_by_status.get("in_progress"),
            Some(&1),
            "trimmed epic must be counted, not skipped: {:?}",
            view.notes
        );
        assert_eq!(
            work.tasks_by_status.get("todo"),
            Some(&1),
            "trimmed task must be counted, not skipped: {:?}",
            view.notes
        );
    }

    #[test]
    fn delivery_groups_tasks_under_capability_via_epic_link() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());

        let store = MarkdownStore::new(dir.path().join("project-management")).unwrap();
        let mk_epic = |_legacy_id: &str, fid: &str, title: &str| Epic {
            id: fid.into(),
            format_id: fid.into(),
            title: title.into(),
            summary: None,
            status: EpicStatus::InProgress,
            work_type: "feat".into(),
            pr_number: None,
            created_at: "2026-07-05T00:00:00Z".into(),
            updated_at: "2026-07-05T00:00:00Z".into(),
        };
        // Epic linked to the capability, plus an unrelated epic whose tasks
        // must NOT roll up under the capability.
        store
            .create_epic(&mk_epic("epic-01a", "EPC-001", "Deliver flow"))
            .unwrap();
        store
            .create_epic(&mk_epic("epic-02b", "EPC-002", "Unrelated"))
            .unwrap();
        // Two tasks under the linked epic (one open, one done) and one task
        // under the unrelated epic.
        store
            .create_task(&task_fixture(
                "task-01a",
                "TSK-001-001",
                "EPC-001",
                "Wire CLI",
                TaskStatus::Todo,
            ))
            .unwrap();
        store
            .create_task(&task_fixture(
                "task-01b",
                "TSK-001-002",
                "EPC-001",
                "Ship it",
                TaskStatus::Complete,
            ))
            .unwrap();
        store
            .create_task(&task_fixture(
                "task-02a",
                "TSK-002-001",
                "EPC-002",
                "Elsewhere",
                TaskStatus::Todo,
            ))
            .unwrap();

        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(
            dir.path().join("docs/capabilities.md"),
            "# caps\n\n```yaml\nid: CAP-001\nname: flow delivery\narea: engine\nstatus: building\nverified_by: []\nepics: [EPC-001, EPC-404]\nadrs: []\n```\n",
        )
        .unwrap();

        let view = collect_status(dir.path());
        let delivery = view.delivery.as_ref().expect("delivery present");
        assert_eq!(delivery.len(), 1);
        let cap = &delivery[0];
        assert_eq!(
            (cap.id.as_str(), cap.status.as_str()),
            ("CAP-001", "building")
        );

        // Only EPC-001 resolves; its two tasks group here (one open of two),
        // while the unrelated epic's task does not leak in.
        assert_eq!(cap.epics.len(), 1);
        let epic = &cap.epics[0];
        assert_eq!(epic.format_id, "EPC-001");
        assert_eq!(epic.total_tasks, 2);
        assert_eq!(epic.open_tasks, 1);
        assert_eq!(epic.next_tasks, vec!["TSK-001-001 Wire CLI"]);

        // A referenced-but-missing epic is surfaced, not silently dropped.
        assert_eq!(cap.missing_epics, vec!["EPC-404"]);

        let rendered = render_delivery(&view);
        assert!(rendered.contains("capability delivery:"), "{rendered:?}");
        assert!(rendered.contains("CAP-001"), "{rendered:?}");
        assert!(
            rendered.contains("EPC-001 Deliver flow  [~ In progress]  tasks 1/2 open"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains("next: TSK-001-001 Wire CLI"),
            "{rendered:?}"
        );
        assert!(
            rendered.contains("EPC-404 (no epic record)"),
            "{rendered:?}"
        );
        // The unrelated epic and its task never appear in the rollup.
        assert!(!rendered.contains("Elsewhere"), "{rendered:?}");
        assert!(!rendered.contains("EPC-002"), "{rendered:?}");
    }

    #[test]
    fn worktrees_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let wt_path = dir.path().join("wt-feature");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                wt_path.to_str().unwrap(),
                "-b",
                "feat/wt",
            ],
        );

        let view = collect_status(dir.path());
        assert_eq!(view.worktrees.len(), 1);
        assert_eq!(view.worktrees[0].name, "wt-feature");

        let rendered = render_status(&view, false);
        assert!(rendered.contains("worktrees: 1"));
        assert!(rendered.contains("wt-feature"));
    }

    #[test]
    fn cleanup_preserves_dirty_and_unproven_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let dirty_path = dir.path().join("wt-dirty");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                dirty_path.to_str().unwrap(),
                "-b",
                "feat/dirty",
            ],
        );
        std::fs::write(dirty_path.join("draft.txt"), "uncommitted\n").unwrap();

        let pending_path = dir.path().join("wt-pending");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                pending_path.to_str().unwrap(),
                "-b",
                "feat/pending",
            ],
        );
        std::fs::write(pending_path.join("pending.txt"), "not landed\n").unwrap();
        git(&pending_path, &["add", "pending.txt"]);
        git(&pending_path, &["commit", "-m", "feat: add pending work"]);

        let view = collect_status(dir.path());
        let dirty = view
            .cleanup
            .iter()
            .find(|item| item.name == GitName::from_text("feat/dirty"))
            .unwrap();
        assert_eq!(
            dirty.disposition,
            CleanupDisposition::PreserveDirty,
            "{:?}",
            view.cleanup
        );
        let pending = view
            .cleanup
            .iter()
            .find(|item| item.name == GitName::from_text("feat/pending"))
            .unwrap();
        assert_eq!(
            pending.disposition,
            CleanupDisposition::RetainUnproven,
            "{:?}",
            view.cleanup
        );
    }

    #[test]
    fn cleanup_recognizes_squash_landing_by_patch_equivalence() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let wt_path = dir.path().join("wt-squashed");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                wt_path.to_str().unwrap(),
                "-b",
                "feat/squashed",
            ],
        );
        std::fs::write(wt_path.join("squashed.txt"), "landed once\n").unwrap();
        git(&wt_path, &["add", "squashed.txt"]);
        git(&wt_path, &["commit", "-m", "feat: add squashed change"]);

        git(dir.path(), &["merge", "--squash", "feat/squashed"]);
        git(dir.path(), &["commit", "-m", "feat: land squashed change"]);

        let view = collect_status(dir.path());
        let squashed = view
            .cleanup
            .iter()
            .find(|item| item.name == GitName::from_text("feat/squashed"))
            .unwrap();
        assert_eq!(
            squashed.disposition,
            CleanupDisposition::Removable,
            "{:?}",
            view.cleanup
        );
        assert!(squashed.proof.contains("patch-equivalent"));
        let rendered = render_status(&view, false);
        let rendered_path = squashed.path.as_deref().expect("worktree has a path");
        assert_eq!(
            std::fs::canonicalize(rendered_path).unwrap(),
            std::fs::canonicalize(&wt_path).unwrap(),
            "reported path must resolve to the linked worktree"
        );
        assert!(
            rendered.contains(&format!(
                "removable worktree feat/squashed -> {rendered_path} (patch-equivalent in main)"
            )),
            "{rendered:?}"
        );
    }

    #[test]
    fn cleanup_rejects_option_shaped_refs_before_git_cherry() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!patch_equivalent(dir.path(), "main", "--unsafe"));
        assert!(!patch_equivalent(dir.path(), "--unsafe", "feat/safe"));
    }

    #[test]
    fn cleanup_does_not_apply_root_dirtiness_to_unattached_branches() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        git(dir.path(), &["branch", "feat/already-landed"]);
        std::fs::write(dir.path().join("local-draft.txt"), "root-only\n").unwrap();

        let view = collect_status(dir.path());
        let branch = view
            .cleanup
            .iter()
            .find(|item| item.name == GitName::from_text("feat/already-landed"))
            .unwrap();
        assert_eq!(
            branch.disposition,
            CleanupDisposition::Removable,
            "{:?}",
            view.cleanup
        );
        assert!(branch.proof.contains("ancestry"));
        let rendered = render_status(&view, false);
        assert!(
            rendered.contains(
                "cleanup: 1 candidate(s) against main\n  removable branch \
                 feat/already-landed (landed by ancestry in main)"
            ),
            "{rendered:?}"
        );
    }

    #[test]
    fn format_counts_empty_and_filled() {
        assert_eq!(format_counts(&BTreeMap::new()), "0");
        let mut counts = BTreeMap::new();
        counts.insert("draft".to_string(), 2);
        counts.insert("in_progress".to_string(), 1);
        assert_eq!(format_counts(&counts), "3 (o draft 2, ~ In progress 1)");
    }
}
