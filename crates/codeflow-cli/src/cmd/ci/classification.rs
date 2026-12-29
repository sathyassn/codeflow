//! Pull request classification (TSK-104, SPC-013 R-64, R-70 to R-72, R-78).
//!
//! A tracked range names its task, a planning amendment names every epic it
//! changes (ADR-0078), and an integration line names the epic verified by
//! its history. A release pull
//! request names its release-integration task (R-120). Every PR names
//! exactly one unit, including projects without durable tracking. The one
//! exception is the workspace root branch the target's `git.root_branch`
//! names (ADR-0074): it collects small workspace edits and carries no
//! `Task:` line.

use std::path::Path;

use codeflow_core::git::GitName;
use codeflow_core::hooks::{GitPolicy, PolicyLevel, Violation};
use codeflow_core::workgraph::acceptance::{journey_requirement_at, JOURNEY_RULE};
use codeflow_core::workgraph::amendment;
use codeflow_core::workgraph::classify::{
    is_secret_scan_exemption, is_spike_path, path_sets, validate_secret_scan_exemption_entry,
    ProjectPaths,
};
use codeflow_core::workgraph::lifecycle::{task_completions_in_range, Graph};
use codeflow_core::workgraph::line_adoption::AdoptionReport;
use codeflow_core::workgraph::work_start::RecordKind;
use codeflow_core::workgraph::{
    check_epic_line, check_epic_line_with_adoptions, durable_work_tracking_enabled,
    durable_work_tracking_enabled_at, resolve_work_target_checked, task_id_from_branch,
};

/// A proven sync's line and merges, or why the range is not one; `None`
/// when the range does not target the epic's line.
pub(super) type SyncProof = Option<Result<(String, Vec<String>), String>>;

/// The value of one `Task:` line in a pull request body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TaskLine {
    /// `Task: TSK-NNN`.
    Tracked(String),
    /// An epic for a planning change or a verified integration line.
    Epic(String),
    /// Several epics, comma separated, for one planning amendment that
    /// changes them all (ADR-0078).
    Epics(Vec<String>),
    /// A named unit where durable tracking is inactive.
    Unit(String),
    /// Anything else after `Task:`.
    Malformed(String),
}

/// Every `Task:` line of `body` outside HTML comments and fenced code. A
/// leading list marker (`- `) is allowed.
pub(super) fn task_lines(body: &str) -> Vec<TaskLine> {
    let visible = super::strip_html_comments(body, true);
    let mut in_fence = false;
    let mut lines = Vec::new();
    for raw in visible.lines() {
        let line = raw.trim_matches([' ', '\t', '\r']);
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let line = line.strip_prefix("- ").unwrap_or(line);
        let Some(value) = line.strip_prefix("Task:") else {
            continue;
        };
        let value = value.trim_matches([' ', '\t', '\r']);
        let value = value
            .strip_prefix('`')
            .and_then(|value| value.strip_suffix('`'))
            .unwrap_or(value)
            .trim_matches([' ', '\t', '\r']);
        lines.push(if let Some(epics) = epic_list(value) {
            epics
        } else if value.is_empty()
            || value.eq_ignore_ascii_case("none")
            || value.to_ascii_lowercase().starts_with("none:")
            || value.contains(['|', '<', '>', '`'])
            || value == "TSK-NNN"
            || value == "EPC-NNN"
        {
            TaskLine::Malformed(value.to_string())
        } else if codeflow_core::workgraph::is_valid_task_format_id(value) {
            TaskLine::Tracked(value.to_string())
        } else if codeflow_core::workgraph::is_valid_epic_format_id(value) {
            TaskLine::Epic(value.to_string())
        } else if value.starts_with("TSK-") || value.starts_with("EPC-") {
            TaskLine::Malformed(value.to_string())
        } else {
            TaskLine::Unit(value.to_string())
        });
    }
    lines
}

/// A comma-separated `Task:` value: `Some(Epics)` for two or more distinct
/// epic ids, `Some(Malformed)` for any other list, `None` for a single
/// value. A task id never takes a list.
fn epic_list(value: &str) -> Option<TaskLine> {
    if !value.contains(',') {
        return None;
    }
    let items: Vec<&str> = value
        .split(',')
        .map(|value| value.trim_matches([' ', '\t']))
        .collect();
    let distinct = items
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        == items.len();
    Some(
        if items.len() > 1
            && distinct
            && items
                .iter()
                .all(|item| codeflow_core::workgraph::is_valid_epic_format_id(item))
        {
            TaskLine::Epics(items.iter().map(ToString::to_string).collect())
        } else {
            TaskLine::Malformed(value.to_string())
        },
    )
}

/// The class a pull request resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Class {
    /// Ordinary code with no work record selected by the request.
    Code,
    /// Tracked work for the task named in the body.
    Tracked { task_id: String },
    /// Only the scanner's ignore file; dependency readiness does not block
    /// the exemption from reaching the trusted base before its work lands.
    SecretScanExemption(ExemptionWork),
    /// A release pull request (SPC-013 R-120): a release head whose body
    /// names the task the release checks select as its owner. They judge
    /// what the range brings and bind that task's completion to the head,
    /// so the task rules do not apply.
    ReleaseIntegration { task_id: String },
    /// A planning amendment of the named epics (ADR-0078): the range
    /// touches records, plans, documentation and `AGENTS.md` outside its
    /// managed block.
    PlanningOnly { epics: Vec<String> },
    /// An epic's integration line landing on its target; each task on it was
    /// classified when it landed on the line.
    EpicLine(String),
    /// The workspace root branch the target's `git.root_branch` names
    /// (ADR-0074); small edits land on it directly, and each nested project
    /// lands through its own repository.
    RootBranch(String),
    /// A sync of the default branch into the epic's integration line
    /// (TSK-1312): every commit beyond the line and the trusted default
    /// branch commit is a clean two-parent merge of a commit on it
    /// ([`codeflow_core::workgraph::main_sync::sync_merges`]). It starts no
    /// work, and its criteria stay frozen.
    MainSync {
        epic: String,
        line: String,
        merges: Vec<String>,
    },
}

/// The existing unit whose reviewed false positive an exemption names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ExemptionWork {
    Task(String),
    Epic(String),
}

impl Class {
    pub(super) fn task_id(&self) -> Option<&str> {
        match self {
            Self::Tracked { task_id }
            | Self::ReleaseIntegration { task_id }
            | Self::SecretScanExemption(ExemptionWork::Task(task_id)) => Some(task_id),
            _ => None,
        }
    }

    /// Task review rows bind ordinary work and its exemption, while release
    /// integration has its own acceptance check.
    pub(super) fn review_task(&self) -> Option<&str> {
        match self {
            Self::ReleaseIntegration { .. } => None,
            _ => self.task_id(),
        }
    }

    pub(super) fn is_secret_scan_exemption(&self) -> bool {
        matches!(self, Self::SecretScanExemption(_))
    }
}

/// A release head (SPC-013 R-120) and the one task the release checks
/// select as the owner of its direct work, when exactly one is eligible.
pub(super) struct ReleaseHead {
    pub owner: Option<String>,
}

/// What the classifier reads.
pub(super) struct Input<'a> {
    pub body: &'a str,
    pub branch: &'a str,
    /// Every path the range touches, as git's exact bytes.
    pub files: &'a [GitName],
    /// The task id the branch carries on a work prefix, if any.
    pub branch_task: Option<String>,
    /// For an `integration/` head: the epic it lands, or why it is not a
    /// verified epic line.
    pub epic_line: Option<Result<String, String>>,
    /// Whether the head is the branch the target's `git.root_branch` names.
    pub root_branch: bool,
    /// Why a range changing these files cannot ride in a planning
    /// amendment ([`amendment::range_problem`]), asked only for a planning
    /// class.
    pub amendment_problem: &'a dyn Fn(&[GitName]) -> Option<String>,
    /// Why an epic a planning amendment names cannot be named: absent from
    /// the head, or cancelled at the target. `None` when it can.
    pub epic_problem: &'a dyn Fn(&str) -> Option<String>,
    /// For an epic whose integration line the range targets: the merges of
    /// a proven sync of the default branch, or why the range is not one.
    /// `None` when the range does not target that epic's line. Asked only
    /// when the range cannot be a planning amendment.
    pub main_sync: &'a dyn Fn(&str) -> SyncProof,
    /// The `git.pr_one_task` level: at `warn` a body that names more than one
    /// task, or another than its branch, is judged by the one task
    /// [`one_task`] settles on; at `block` it has no class.
    pub one_task: PolicyLevel,
}

/// The one `Task:` line a pull request is judged by, and the fault of form
/// when its body does not name exactly that one (`git.pr_one_task`).
///
/// A branch that carries a task is judged by that task whatever the body
/// says. Otherwise the first task or epic named counts, as it would alone. A
/// body that names nothing on a branch that carries nothing stays as it is:
/// the class rules refuse it, since no check could be bound to any work.
/// The fault repeats no text of the body (TSK-1040).
fn one_task(input: &Input<'_>) -> (Option<TaskLine>, Option<String>) {
    let lines = task_lines(input.body);
    let count = lines.len();
    let first = lines.into_iter().next();
    let listed = match &first {
        Some(TaskLine::Malformed(value)) => first_listed_task(value),
        _ => None,
    };
    if let Some(carried) = &input.branch_task {
        let own = Some(TaskLine::Tracked(carried.clone()));
        let fault = match &first {
            _ if count > 1 => several(count),
            _ if listed.is_some() => SEVERAL_TASKS.to_string(),
            line if *line == own => return (own, None),
            Some(TaskLine::Tracked(_)) => format!(
                "the `Task:` line names another task than branch '{}' ({carried})",
                input.branch
            ),
            Some(TaskLine::Epic(_) | TaskLine::Epics(_)) => {
                "a task branch must name its own task".to_string()
            }
            Some(TaskLine::Malformed(_) | TaskLine::Unit(_)) => NOT_AN_ID.to_string(),
            None => NO_LINE.to_string(),
        };
        return (own, Some(fault));
    }
    if count > 1 {
        return (
            listed.map(TaskLine::Tracked).or(first),
            Some(several(count)),
        );
    }
    match listed {
        Some(task) => (
            Some(TaskLine::Tracked(task)),
            Some(SEVERAL_TASKS.to_string()),
        ),
        None => (first, None),
    }
}

fn several(count: usize) -> String {
    format!("the body has {count} `Task:` lines; a pull request has exactly one class")
}

const SEVERAL_TASKS: &str = "the `Task:` line is not a list of distinct epics; only a planning amendment names several, as `Task: EPC-001, EPC-002`, and a task id never takes a list";
const NOT_AN_ID: &str = "the `Task:` line is neither `TSK-NNN` nor `EPC-NNN`";
const NO_LINE: &str =
    "no `Task:` line; name the task, or the epic for a planning change or integration line";

/// The first id of a comma-separated list of task ids only.
fn first_listed_task(value: &str) -> Option<String> {
    let items: Vec<&str> = value
        .split(',')
        .map(|item| item.trim_matches([' ', '\t']))
        .collect();
    (items.len() > 1
        && items
            .iter()
            .all(|item| codeflow_core::workgraph::is_valid_task_format_id(item)))
    .then(|| items[0].to_string())
}

/// Whether a fault of [`one_task`] refuses the class: at `block`, and for a
/// secret-scan exemption at every level, since what the secret scan lets
/// through is tied to exactly the work its body names.
fn one_task_refuses(input: &Input<'_>) -> bool {
    input.one_task == PolicyLevel::Block || is_secret_scan_exemption(input.files)
}

/// The fault of form [`one_task`] found, as `codeflow ci` prints it when
/// `git.pr_one_task` lets the pull request go on.
fn one_task_note(input: &Input<'_>) -> Option<String> {
    if one_task_refuses(input) {
        return None;
    }
    let (_, fault) = one_task(input);
    fault.map(|fault| {
        let judged = if input.branch_task.is_some() {
            "the task its branch carries"
        } else {
            "the first one named"
        };
        format!("{fault}; the checks judge this pull request by {judged}")
    })
}

/// Resolve the class, or the reason the pull request has none.
pub(super) fn classify(input: &Input<'_>) -> Result<Class, String> {
    let (line, fault) = one_task(input);
    if let Some(fault) = fault.filter(|_| one_task_refuses(input)) {
        return Err(fault);
    }
    match line {
        Some(TaskLine::Tracked(task_id)) => {
            if is_secret_scan_exemption(input.files) {
                Ok(Class::SecretScanExemption(ExemptionWork::Task(task_id)))
            } else {
                Ok(Class::Tracked { task_id })
            }
        }
        Some(TaskLine::Epic(epic)) => {
            if input.branch.starts_with("integration/") {
                return match &input.epic_line {
                    Some(Ok(actual)) if actual == &epic => Ok(Class::EpicLine(epic)),
                    Some(Ok(actual)) => Err(format!(
                        "the `Task:` line does not match the line's {actual}"
                    )),
                    Some(Err(reason)) => Err(reason.clone()),
                    None => Err(format!("'{}' is not a verified epic line", input.branch)),
                };
            }
            if is_secret_scan_exemption(input.files) {
                if let Some(problem) = (input.epic_problem)(&epic) {
                    return Err(problem);
                }
                Ok(Class::SecretScanExemption(ExemptionWork::Epic(epic)))
            } else {
                planning_or_sync(input, epic)
            }
        }
        Some(TaskLine::Epics(epics)) => {
            if input.branch.starts_with("integration/") {
                return Err(
                    "an integration line lands one epic; the `Task:` line names several".into(),
                );
            }
            planning(input, epics)
        }
        Some(TaskLine::Malformed(value)) if value.contains(',') => Err(SEVERAL_TASKS.into()),
        Some(TaskLine::Malformed(_) | TaskLine::Unit(_)) => Err(NOT_AN_ID.into()),
        None if input.root_branch => Ok(Class::RootBranch(input.branch.to_string())),
        None => Err(NO_LINE.into()),
    }
}

/// A planning amendment of `epics` (ADR-0078): each epic can be named, and
/// the range carries only what a planning amendment may, `AGENTS.md` only
/// while its managed block is the target's.
fn planning(input: &Input<'_>, epics: Vec<String>) -> Result<Class, String> {
    if let Some(problem) = epics.iter().find_map(|epic| (input.epic_problem)(epic)) {
        return Err(problem);
    }
    match (input.amendment_problem)(input.files) {
        Some(problem) => Err(problem),
        None => Ok(Class::PlanningOnly { epics }),
    }
}

/// One epic named off its line: a planning amendment when the range carries
/// only what one may, else a sync of the default branch into the epic's
/// line when its history proves one (TSK-1312). A range that is neither is
/// refused with both reasons when it targets the epic's line.
fn planning_or_sync(input: &Input<'_>, epic: String) -> Result<Class, String> {
    if let Some(problem) = (input.epic_problem)(&epic) {
        return Err(problem);
    }
    let Some(problem) = (input.amendment_problem)(input.files) else {
        return Ok(Class::PlanningOnly { epics: vec![epic] });
    };
    match (input.main_sync)(&epic) {
        None => Err(problem),
        Some(Ok((line, merges))) => Ok(Class::MainSync { epic, line, merges }),
        Some(Err(reason)) => Err(format!(
            "{problem}; nor is it a sync of the default branch into the line: {reason}"
        )),
    }
}

/// The range a pull request is judged on: the base as named and as a
/// commit, and the head.
pub(super) struct Range<'a> {
    pub base: &'a str,
    pub head: &'a str,
    /// The branch the range lands on: `--into`, the host's pull request
    /// target, a named base, else the default work target; never the
    /// commit that bounds the range (a SHA base names no branch).
    pub target: &'a str,
}

/// The branch `git.root_branch` names in the policy at `base`. It is read at
/// the target, so a pull request cannot name its own head as the root.
pub(super) fn root_branch_at(root: &Path, base: &str) -> Result<Option<String>, String> {
    let Some(text) = codeflow_core::hooks::landed_policy::policy_text_at(root, base)? else {
        return Ok(None);
    };
    let policy: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("cannot read root-branch policy: {error}"))?;
    match policy.get("git").and_then(|git| git.get("root_branch")) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(|name| Some(name.to_string()))
            .ok_or_else(|| "cannot read root_branch: expected a string".to_string()),
    }
}

/// Whether durable work tracking is on at the head or at the target, so a
/// pull request cannot switch it off for itself.
pub(super) fn tracking_on(root: &Path, range: Option<&Range<'_>>) -> Result<bool, String> {
    let mut enabled = durable_work_tracking_enabled(root).map_err(|error| error.to_string())?;
    if let Some(range) = range {
        for revision in [range.base, range.head] {
            enabled |= durable_work_tracking_enabled_at(root, revision)?;
        }
    }
    Ok(enabled)
}

/// With durable tracking on, an `integration/*` head that is not a release
/// branch lands only as a verified epic line or as the root branch the
/// target's policy names, whatever the body's `Task:` line says. Judged
/// before any body-specific class, so naming a task cannot admit an
/// unverified line. Returns whether the head is eligible.
fn integration_line_eligible(
    root: &Path,
    branch: &str,
    range: &Range<'_>,
    tagged: &mut Vec<super::TaggedViolation>,
) -> bool {
    let root_branch = match root_branch_at(root, range.base) {
        Ok(name) => name,
        Err(error) => {
            push(tagged, RULE, error, HINT);
            return false;
        }
    };
    if !branch.starts_with("integration/") || root_branch.as_deref() == Some(branch) {
        return true;
    }
    match check_epic_line(root, branch, range.target, range.base, range.head) {
        Ok(_) => true,
        Err(reason) => {
            push(
                tagged,
                RULE,
                format!("'{branch}' is not a verified epic line or the workspace root branch: {reason}"),
                "land an integration/ branch as its epic's verified line or as the branch `git.root_branch` names; other work goes on a task or planning branch",
            );
            false
        }
    }
}

/// A pull request whose host supplied no body (a Bitbucket description it
/// cannot read) still has its `integration/*` head judged, when durable
/// tracking is on; the body-specific classes wait for the body.
pub(super) fn bodyless_line_check(
    root: &Path,
    branch: &str,
    range: Option<&Range<'_>>,
    tagged: &mut Vec<super::TaggedViolation>,
    ran: &mut Vec<&str>,
) {
    let Some(range) = range else {
        return;
    };
    if !branch.starts_with("integration/") {
        return;
    }
    match tracking_on(root, Some(range)) {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tagged.push(super::TaggedViolation {
                sha: None,
                violation: super::tracking_state_violation(error),
            });
            return;
        }
    }
    ran.push("classification");
    integration_line_eligible(root, branch, range, tagged);
}

/// A range judged without a pull request body, such as the pre-push run,
/// whose branch carries its task (`task/TSK-NNN-…`): the journey rule
/// (R-53) needs only that task's record at the head and the paths the
/// range changes, so it runs here as it does for a tracked pull request,
/// and a push reaches the verdict its pull request will (TSK-223). Other
/// classification rules wait for the body.
pub(super) fn branch_journey(
    root: &Path,
    git: &GitPolicy,
    branch: &str,
    range: Option<&Range<'_>>,
    stacked: &[codeflow_core::workgraph::work_start::ReviewedPin],
    tagged: &mut Vec<super::TaggedViolation>,
    ran: &mut Vec<&str>,
) {
    let Some(range) = range else {
        return;
    };
    // The task as the judged head carries it, so a run from another checkout
    // (a push of a branch other than the one checked out) still finds it.
    let task_id = match super::branch_task_at(root, branch, range.head) {
        Ok(Some(task)) => task,
        Ok(None) => return,
        Err(error) => {
            push(tagged, RULE, error, HINT);
            return;
        }
    };
    // Tracking as the judged head carries it too, so a run from a checkout
    // without tracking (a push from `main`) still sees a head that adds it.
    let tracking = match (
        tracking_on(root, Some(range)),
        durable_work_tracking_enabled_at(root, range.head),
    ) {
        (Err(error), _) | (_, Err(error)) => Err(error),
        (Ok(here), Ok(at_head)) => Ok(here || at_head),
    };
    match tracking {
        Ok(true) => {}
        Ok(false) => return,
        // The finding the pull request check gives for an unreadable state.
        Err(error) => {
            tagged.push(super::TaggedViolation {
                sha: None,
                violation: super::tracking_state_violation(error),
            });
            ran.push("journey");
            return;
        }
    }
    ran.push("journey");
    // A branch stacked on reviewed predecessor heads (issue #69) answers
    // for the paths it changes after them, and the predecessors' own pull
    // requests answer for theirs (SPC-013 R-53, TSK-234).
    let stack = match codeflow_core::workgraph::work_start::stack_base(root, stacked) {
        Ok(stack) => stack.map(|stack| stack.to_string()),
        Err(error) => {
            push_unlisted(tagged, &error);
            return;
        }
    };
    match journey_paths(root, range.base, range.head, stack.as_deref()) {
        Ok(files) => journey(root, git, &task_id, range.head, &files, tagged),
        Err(error) => push_unlisted(tagged, &error),
    }
}

/// The paths a range answers for under the journey rule (SPC-013 R-53,
/// TSK-234): what its own commits change, read per commit, and what each
/// merge changes against the automatic remerge of its parents
/// ([`codeflow_core::workgraph::acceptance::owned_paths`]). Without a
/// stack, the range's net change from its target is included too; with
/// one, the predecessor's commits up to `stack` are its own pull request's.
fn journey_paths(
    root: &Path,
    base: &str,
    head: &str,
    stack: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut hide = vec![base];
    hide.extend(stack);
    let mut files = codeflow_core::workgraph::acceptance::owned_paths(root, head, &hide)?;
    if stack.is_none() {
        // The net change can name a path the walked range never touched
        // (a merge base shared by two lines), so its names are checked raw
        // too, as `owned_paths` checks its own.
        for (_, raw) in parse_name_status_raw(&name_status(root, base, head)?)? {
            let path = codeflow_core::workgraph::acceptance::rule_name(&raw)?;
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// The journey rule for a pull request's task over its whole range.
fn range_journey(
    root: &Path,
    git: &GitPolicy,
    task_id: &str,
    range: &Range<'_>,
    tagged: &mut Vec<super::TaggedViolation>,
) {
    match journey_paths(root, range.base, range.head, None) {
        Ok(paths) => journey(root, git, task_id, range.head, &paths, tagged),
        Err(error) => push_unlisted(tagged, &error),
    }
}

/// The finding for a range whose paths cannot be listed: the one the pull
/// request check gives for that failure.
fn push_unlisted(tagged: &mut Vec<super::TaggedViolation>, error: &str) {
    push(
        tagged,
        RULE,
        format!("cannot list the paths the range changes: {error}"),
        "pass --base and --head so CI can read the range; redo an octopus merge as two-parent merges; rename a file whose name is not UTF-8",
    );
}

/// Where durable tracking is off: whether the body names exactly one unit
/// that matches the branch, or the range is on the root branch the target's
/// policy names, which carries no `Task:` line.
fn names_its_unit(
    root: &Path,
    body: &str,
    branch: &str,
    range: Option<&Range<'_>>,
) -> Result<bool, String> {
    Ok(match task_lines(body).as_slice() {
        [TaskLine::Tracked(id)] => task_id_from_branch(root, branch)
            .map_err(|error| error.to_string())?
            .is_none_or(|carried| carried == *id),
        [TaskLine::Epic(_) | TaskLine::Epics(_) | TaskLine::Unit(_)] => {
            task_id_from_branch(root, branch)
                .map_err(|error| error.to_string())?
                .is_none()
        }
        [] => match range {
            Some(range) => root_branch_at(root, range.base)?.as_deref() == Some(branch),
            None => false,
        },
        _ => false,
    })
}

/// Decide whether full classification applies, recording a refusal for any
/// unreadable tracking state or invalid unit name before dispatch can return.
fn classification_applies(
    root: &Path,
    body: &str,
    branch: &str,
    range: Option<&Range<'_>>,
    tagged: &mut Vec<super::TaggedViolation>,
) -> bool {
    match tracking_on(root, range) {
        Ok(true) => true,
        Ok(false) => {
            match names_its_unit(root, body, branch, range) {
                Ok(true) => {},
                Ok(false) => push_one_task(
                    tagged,
                    PolicyLevel::Warn,
                    "the PR must have exactly one non-empty, non-placeholder Task: unit name matching its branch".into(),
                ),
                Err(error) => push(tagged, RULE, error, HINT),
            }
            false
        }
        Err(error) => {
            tagged.push(super::TaggedViolation {
                sha: None,
                violation: super::tracking_state_violation(error),
            });
            false
        }
    }
}

/// Run the classification for `codeflow ci`. Classification judges the
/// whole range against the target's own state: tracking is on when it is on
/// at the target or at the head, and the paths are the range's diff from
/// the merge-base, merge resolutions included. Returns the validated class,
/// or `None` when the pull request was not classified.
#[allow(clippy::too_many_arguments)] // The run's shared state, passed once.
pub(super) fn dispatch(
    root: &Path,
    git: &GitPolicy,
    body: &str,
    branch: &str,
    range: Option<&Range<'_>>,
    release: Option<&ReleaseHead>,
    trusted: Option<&str>,
    tagged: &mut Vec<super::TaggedViolation>,
    ran: &mut Vec<&str>,
) -> Option<Class> {
    ran.push("classification");
    if !classification_applies(root, body, branch, range, tagged) {
        unread_spike_scope(root, branch, range, tagged);
        return None;
    }
    let Some(range) = range else {
        push(
            tagged,
            RULE,
            "the range could not be read, so the pull request cannot be classified".to_string(),
            "pass --base and --head so CI can read the range",
        );
        return None;
    };
    let changes = match range_changes(root, range.base, range.head) {
        Ok(changes) => changes,
        Err(error) => {
            push(
                tagged,
                RULE,
                format!("cannot list the paths the range changes: {error}"),
                "pass --base and --head so CI can read the range",
            );
            return None;
        }
    };
    if release.is_none() && !integration_line_eligible(root, branch, range, tagged) {
        return None;
    }
    let files: Vec<GitName> = changes.iter().map(|(_, path)| path.clone()).collect();
    let amendment_problem =
        |files: &[GitName]| amendment::range_problem_at(root, range.base, range.head, files);
    let epic_problem = |epic: &str| amendment::epic_problem(root, range.base, range.head, epic);
    // The branch's task from the judged head under the run's policy
    // (TSK-350 AC-1), so the class does not depend on the checkout.
    let judged = codeflow_core::workgraph::judged_task_id;
    let branch_task = judged(root, &git.branch_prefixes, branch, range.head)
        .map_err(|error| push(tagged, RULE, error.to_string(), HINT))
        .ok()?;
    let root_branch = root_branch_at(root, range.base)
        .map_err(|error| push(tagged, RULE, error, HINT))
        .ok()?;
    let epic_line = branch.starts_with("integration/").then(|| {
        check_epic_line_with_adoptions(root, branch, range.target, range.base, range.head)
    });
    let input = Input {
        body,
        branch,
        files: &files,
        branch_task,
        epic_line: epic_line.as_ref().map(epic_line_id),
        root_branch: root_branch.as_deref() == Some(branch),
        amendment_problem: &amendment_problem,
        epic_problem: &epic_problem,
        main_sync: &|epic: &str| main_sync(root, range, trusted, epic),
        one_task: git.pr_one_task_level(),
    };
    let class = report_classification(&input, (root, range), &changes, release, tagged)?;
    // 4.3.1 refused every request without a class, so one judged as code
    // keeps both rules on any branch. Elsewhere they reach what they reached
    // there: no selection rule on `plan/`, and a spike's scope only for a
    // request that names a task.
    let as_code = matches!(&class, Class::Code);
    if as_code || !branch.starts_with("plan/") {
        selection_check(root, branch, range, &files, tagged);
    }
    if branch.starts_with("spike/") && (as_code || class.task_id().is_some()) {
        spike_paths(class.task_id().unwrap_or_default(), &files, tagged);
    }
    announce(&class, epic_line.as_ref(), &task_shown(root, range, &input));
    match &class {
        Class::Code => {
            range_journey(root, git, "", range, tagged);
        }
        Class::Tracked { task_id } | Class::SecretScanExemption(ExemptionWork::Task(task_id)) => {
            let anchor = Anchor {
                own_branch: input.branch_task.as_deref() == Some(task_id.as_str()),
                level: git.work_planning_level(),
                records: git.work_records_level(),
                one_task: input.one_task,
                branch,
                base: range.base,
                head: range.head,
                exemption: class.is_secret_scan_exemption(),
            };
            tracked(root, task_id, anchor, &files, &changes, tagged);
            range_journey(root, git, task_id, range, tagged);
        }
        Class::ReleaseIntegration { task_id } => {
            range_journey(root, git, task_id, range, tagged);
        }
        _ => {}
    }
    Some(class)
}

fn report_classification(
    input: &Input<'_>,
    repo_range: (&Path, &Range<'_>),
    changes: &[(String, GitName)],
    release: Option<&ReleaseHead>,
    tagged: &mut Vec<super::TaggedViolation>,
) -> Option<Class> {
    let checked = if let Some(Ok(epic)) = &input.epic_line {
        if release.is_none() && !input.root_branch && !is_secret_scan_exemption(input.files) {
            let (named, fault) = one_task(input);
            if let Some(fault) = fault {
                push_one_task(tagged, PolicyLevel::Warn, fault);
            } else if named != Some(TaskLine::Epic(epic.clone())) {
                push_one_task(
                    tagged,
                    PolicyLevel::Warn,
                    format!("the `Task:` line does not match the verified line's {epic}"),
                );
            }
            Ok(Class::EpicLine(epic.clone()))
        } else {
            judged_class(input, repo_range, changes, release)
        }
    } else {
        if let Some(note) = one_task_note(input) {
            push_one_task(tagged, input.one_task, note);
        }
        judged_class(input, repo_range, changes, release)
    };
    let class = match checked {
        Ok(class) => class,
        Err(reason)
            if release.is_none()
                && !is_secret_scan_exemption(input.files)
                && !input.branch.starts_with("integration/")
                && matches!(
                    reason.as_str(),
                    NO_LINE
                        | NOT_AN_ID
                        | SEVERAL_TASKS
                        | amendment::MISSING_EPIC_RECORD
                        | amendment::MISSING_TASK_RECORD
                ) =>
        {
            push_one_task(
                tagged,
                PolicyLevel::Warn,
                format!("unclassified pull request: {reason}; applying the code checks"),
            );
            Class::Code
        }
        Err(reason) => {
            push(
                tagged,
                RULE,
                format!("unclassified pull request: {reason}"),
                HINT,
            );
            return None;
        }
    };
    Some(class)
}

/// The class of `input` after every step that can change or refuse it.
fn judged_class(
    input: &Input<'_>,
    (root, range): (&Path, &Range<'_>),
    changes: &[(String, GitName)],
    release: Option<&ReleaseHead>,
) -> Result<Class, String> {
    classify(input)
        .and_then(|class| cancellation_entry(root, input.branch, range, input.files, class))
        .and_then(|class| exemption_entry(root, range, changes, class))
        .map(|class| release_class(release, class))
        // Last, so every class a later step produces (a demoted exemption, a
        // release integration) is judged as the task it finally names.
        .and_then(|class| named_task_entry(input, (root, range), class))
}

/// Whether the range is a sync of the default branch into `epic`'s line
/// (TSK-1312). Only a range that targets that line can be one. The default
/// branch is the commit the run's authority names (`--policy-from`, the
/// default branch's own commit in the hosted check), bound by id; a run
/// without one has nothing to trust and is refused.
fn main_sync(root: &Path, range: &Range<'_>, trusted: Option<&str>, epic: &str) -> SyncProof {
    let line = range.target;
    if codeflow_core::workgraph::line_adoption::epic_id(line).ok()? != epic {
        return None;
    }
    Some(match trusted {
        None => Err("there is no default branch commit to trust; the run names none with --policy-from, as the hosted policy check does".to_string()),
        Some(trusted) => {
            codeflow_core::workgraph::main_sync::sync_merges(root, range.base, range.head, trusted)
                .map(|merges| (line.to_string(), merges))
        }
    })
}

type EpicLineResult = Result<(String, AdoptionReport), String>;

fn epic_line_id(result: &EpicLineResult) -> Result<String, String> {
    result
        .as_ref()
        .map(|(epic, _)| epic.clone())
        .map_err(Clone::clone)
}

/// Whether a message may repeat `task`: the branch spells it out, or a task
/// record holds it (TSK-1040).
fn task_shown<'a>(
    root: &'a Path,
    range: &'a Range<'a>,
    input: &'a Input<'a>,
) -> impl Fn(&str) -> bool + 'a {
    move |task| {
        branch_spells(input.branch, task)
            || input.branch_task.as_deref() == Some(task)
            || amendment::task_recorded(root, range.base, range.head, task)
    }
}

/// Whether the branch name spells out `task` as a path segment or its prefix.
fn branch_spells(branch: &str, task: &str) -> bool {
    branch.split('/').any(|part| {
        part == task
            || part
                .strip_prefix(task)
                .is_some_and(|rest| rest.starts_with('-'))
    })
}

/// A task the body names, and the branch does not carry, must have a task
/// record before any message repeats it: until then the identifier is the
/// body's own text, and the policy run's log carries none of the body
/// (TSK-1040).
fn named_task_entry(
    input: &Input<'_>,
    (root, range): (&Path, &Range<'_>),
    class: Class,
) -> Result<Class, String> {
    let (Class::Tracked { task_id: named }
    | Class::ReleaseIntegration { task_id: named }
    | Class::SecretScanExemption(ExemptionWork::Task(named))) = &class
    else {
        return Ok(class);
    };
    // The branch name is not the body: a task it spells out is already in
    // every context line, whether or not its record is visible yet.
    let spelled = branch_spells(input.branch, named);
    if spelled || input.branch_task.as_deref() == Some(named.as_str()) {
        return Ok(class);
    }
    match amendment::task_problem(root, range.base, range.head, named) {
        Some(problem) => Err(problem),
        None => Ok(class),
    }
}

/// The task-named cancellation is an amendment and starts no work. Both
/// entry points use the same merge-base and range validation.
fn cancellation_entry(
    root: &Path,
    branch: &str,
    range: &Range<'_>,
    files: &[GitName],
    class: Class,
) -> Result<Class, String> {
    if branch.starts_with("plan/") {
        if let Class::Tracked { task_id } = &class {
            if let Some(cancelled) = amendment::cancelled_standalone(
                root,
                range.base,
                range.head,
                files,
                amendment::CancellationJudge::PullRequest(task_id),
            )? {
                if cancelled != *task_id {
                    return Err(format!(
                        "the `Task:` line does not name the cancelled task {cancelled}"
                    ));
                }
                return Ok(Class::PlanningOnly { epics: Vec::new() });
            }
        }
    }
    Ok(class)
}

/// A push has no Task line yet, and the same `plan/` range may be an
/// epic's planning amendment. Refuse only a new cancelled standalone record
/// that no `Task:` line could make valid; the PR binds the rest.
pub(super) fn cancellation_push_check(
    root: &Path,
    branch: &str,
    range: Option<&Range<'_>>,
    tagged: &mut Vec<super::TaggedViolation>,
) {
    let Some(range) = range.filter(|_| branch.starts_with("plan/")) else {
        return;
    };
    let result = range_changes(root, range.base, range.head).and_then(|changes| {
        let paths: Vec<_> = changes.into_iter().map(|(_, path)| path).collect();
        amendment::cancelled_standalone(
            root,
            range.base,
            range.head,
            &paths,
            amendment::CancellationJudge::Push,
        )
    });
    if let Err(problem) = result {
        push(tagged, RULE, problem, HINT);
    }
}

/// An exemption adds or edits the regular file; it cannot remove or replace it.
/// A task-named range of another shape stays ordinary tracked work, as it was
/// before the class existed; an epic-named one is refused.
fn exemption_entry(
    root: &Path,
    range: &Range<'_>,
    changes: &[(String, GitName)],
    class: Class,
) -> Result<Class, String> {
    let Class::SecretScanExemption(work) = class else {
        return Ok(class);
    };
    let shape = if matches!(changes, [(status, _)] if status == "A" || status == "M") {
        validate_secret_scan_exemption_entry(root, range.base, range.head)
    } else {
        Err("a secret-scan exemption must add or modify .gitleaksignore; deletions and type changes are not exemptions".into())
    };
    match (shape, work) {
        (Ok(()), work) => Ok(Class::SecretScanExemption(work)),
        (Err(_), ExemptionWork::Task(task_id)) => Ok(Class::Tracked { task_id }),
        (Err(problem), ExemptionWork::Epic(_)) => Err(problem),
    }
}

/// Print the class and the direct commits its reviewer is accepting.
fn announce(class: &Class, line: Option<&EpicLineResult>, shown: &dyn Fn(&str) -> bool) {
    let adoptions = line
        .and_then(|result| result.as_ref().ok())
        .map(|(_, report)| report);
    match class {
        Class::Code => println!("codeflow ci: pull request class: code"),
        // The task is the body's own text unless a record vouches for it, so
        // only the epic, which `epic_problem` has checked, is named.
        Class::SecretScanExemption(ExemptionWork::Task(_)) => println!(
            "codeflow ci: pull request class: secret-scan exemption for the named task (only .gitleaksignore; dependency readiness is not required)"
        ),
        Class::SecretScanExemption(ExemptionWork::Epic(id)) => println!(
            "codeflow ci: pull request class: secret-scan exemption for {id} (only .gitleaksignore; dependency readiness is not required)"
        ),
        Class::PlanningOnly { epics } => println!(
            "codeflow ci: pull request class: planning-only amendment of {}",
            if epics.is_empty() { "no epic".to_string() } else { epics.join(", ") }
        ),
        Class::EpicLine(epic) => {
            print!("codeflow ci: pull request class: epic integration line of {epic}");
            if let Some(report) = adoptions {
                for entry in &report.adopted {
                    print!(
                        " (adopts {}: {}, reviewed at {})",
                        &entry.commit[..9],
                        entry.reason.escape_debug(),
                        entry.review.escape_debug()
                    );
                }
            }
            println!();
            if let Some(report) = adoptions {
                for entry in &report.outside_range {
                    let note = codeflow_core::remedy::Finding::new(
                        format!(
                            "the {epic} line_adoptions entry for {} names a commit outside the range, so it adopts nothing here",
                            entry.commit
                        ),
                        codeflow_core::remedy::LINE_ADOPTION_OUTSIDE_RANGE
                            .with(&[("epic", epic.as_str())]),
                    );
                    println!("{}", note.line("codeflow ci", "note"));
                }
            }
        }
        Class::RootBranch(name) => {
            println!("codeflow ci: pull request class: workspace root branch {name}");
        }
        Class::MainSync {
            epic,
            line,
            merges,
        } => {
            let merges: Vec<&str> = merges.iter().map(|merge| &merge[..9]).collect();
            println!(
                "codeflow ci: pull request class: sync of the default branch into {} for {epic} (clean merges {}; the criteria stay frozen)",
                codeflow_core::git::display_text(line),
                merges.join(", ")
            );
        }
        Class::Tracked { task_id } => println!(
            "codeflow ci: pull request class: tracked {} (from the Task: line)",
            if shown(task_id) { task_id } else { "the named task" }
        ),
        Class::ReleaseIntegration { task_id } => println!(
            "codeflow ci: pull request class: release integration {} (from the Task: line)",
            if shown(task_id) { task_id } else { "the named task" }
        ),
    }
}

/// On a release head, a `Task:` line naming the task the release checks
/// select as its owner names the release pull request (SPC-013 R-120).
/// Any other task, such as a cancelled holder or one completed before the
/// range, keeps the task rules.
fn release_class(release: Option<&ReleaseHead>, class: Class) -> Class {
    match class {
        Class::Tracked { task_id }
            if release.is_some_and(|release| release.owner.as_deref() == Some(&task_id)) =>
        {
            Class::ReleaseIntegration { task_id }
        }
        class => class,
    }
}

/// A selection lands only by a planning pull request (SPC-013 R-43): a range
/// that removes a task's `awaiting_selection` off a `plan/` branch blocks.
fn selection_check(
    root: &Path,
    branch: &str,
    range: &Range<'_>,
    files: &[GitName],
    tagged: &mut Vec<super::TaggedViolation>,
) {
    let touches_records = files
        .iter()
        .any(|file| file.starts_with(b"project-management/"));
    if touches_records {
        match codeflow_core::workgraph::readiness::selections_in_range(root, range.base, range.head)
        {
            Ok(selected) => {
                for task_id in selected {
                    push(
                        tagged,
                        "work.selection",
                        format!("{task_id}'s awaiting_selection is removed on '{branch}'"),
                        "a selection lands only by a planning pull request from a plan/ branch (SPC-013 R-43)",
                    );
                }
            }
            Err(error) => push(
                tagged,
                "work.selection",
                format!("cannot read the records of the range: {error}"),
                "pass --base and --head so CI can read the range",
            ),
        }
    }
}

const RULE: &str = "work.classification";
const HINT: &str = codeflow_core::remedy::WORK_CLASSIFICATION.text;

fn push(tagged: &mut Vec<super::TaggedViolation>, rule: &str, message: String, hint: &str) {
    tagged.push(super::TaggedViolation {
        sha: None,
        violation: Violation::always_blocking(rule, message, hint),
    });
}

/// One fault of the rule that a pull request names one task. At `block` it is
/// the classification refusal it always was, and it names the command for the
/// lighter rules; at `warn` it is a note under its own rule id, so that the
/// other classification refusals keep their level.
fn push_one_task(tagged: &mut Vec<super::TaggedViolation>, level: PolicyLevel, message: String) {
    if level == PolicyLevel::Block {
        tagged.push(super::TaggedViolation {
            sha: None,
            violation: Violation::always_blocking(RULE, message, HINT).by_a_rule_of_form(),
        });
        return;
    }
    tagged.push(super::TaggedViolation {
        sha: None,
        violation: Violation::new(
            "work.one_task",
            level,
            message,
            codeflow_core::remedy::WORK_CLASSIFICATION.remedy(),
        ),
    });
}

/// Tracked work: the record cannot authorise itself (R-78), the anchored
/// preflight holds for the named task (R-72), and a spike lands only its
/// findings (R-64). When the branch carries the same task, `codeflow ci`'s
/// own-branch preflight already reports an anchor failure (with the visible
/// workgraph check), so it is not reported twice here.
/// How a tracked task's anchor failure is reported: not at all on its own
/// branch (the own-branch preflight reports it), else at the
/// `git.work_planning` level (TSK-133).
#[derive(Clone, Copy)]
struct Anchor<'a> {
    own_branch: bool,
    level: PolicyLevel,
    /// The `git.work_records` level, for a request that closes two tasks.
    records: PolicyLevel,
    /// The `git.pr_one_task` level, for another task's new record.
    one_task: PolicyLevel,
    /// The branch under judgement and the head its records are read at:
    /// CI judges a pull request head from a base checkout.
    branch: &'a str,
    base: &'a str,
    head: &'a str,
    exemption: bool,
}

fn anchor_failure(
    tagged: &mut Vec<super::TaggedViolation>,
    level: PolicyLevel,
    message: String,
    hint: codeflow_core::remedy::Remedy,
) {
    tagged.push(super::TaggedViolation {
        sha: None,
        violation: Violation::new("work.stable_planning_anchor", level, message, hint),
    });
}

fn tracked(
    root: &Path,
    task_id: &str,
    anchor: Anchor<'_>,
    files: &[GitName],
    changes: &[(String, GitName)],
    tagged: &mut Vec<super::TaggedViolation>,
) {
    let Anchor { branch, head, .. } = anchor;
    task_record_additions(root, task_id, anchor, changes, tagged);
    // A range of planning records only that corrects a completed
    // standalone task, named by the Task line or followed up by the task
    // it names in any status, starts no work, so there is nothing to admit
    // (ADR-0080). A validated redaction of the named record also starts no
    // work (ADR-0084). Its own branch keeps the own-branch preflight.
    if !anchor.own_branch
        && codeflow_core::workgraph::acceptance::records_correction(
            root,
            anchor.base,
            head,
            task_id,
            files,
        )
        .unwrap_or(false)
    {
        println!(
            "codeflow ci: this range only corrects a completed standalone record that {task_id} names or follows up, or redacts the named record, and starts no work, so the anchored preflight does not apply (ADR-0080, ADR-0084)"
        );
        return;
    }
    // The record at the head first: a standalone record is on its branch,
    // not in a base checkout.
    let declared = match super::work_target_at(root, branch, head, task_id) {
        Ok(target) => target,
        Err(error) => {
            push(tagged, RULE, error, HINT);
            return;
        }
    };
    // The own-branch preflight prints any resolution note and reports a
    // diverged target; this check reports it only for another task's claim.
    let target = match resolve_work_target_checked(root, declared.as_deref()) {
        Ok(resolved) => resolved.map_or_else(|| "main".to_string(), |r| r.target),
        Err(error) if super::work_start_reader_error(&error) => {
            tagged.push(super::TaggedViolation {
                sha: None,
                violation: super::tracking_state_violation(error),
            });
            return;
        }
        Err(_) if anchor.own_branch => return,
        Err(error) => {
            anchor_failure(
                tagged,
                anchor.level,
                error.to_string(),
                codeflow_core::remedy::WORK_START_RECONCILE.with(&[("id", task_id)]),
            );
            return;
        }
    };
    let admission = if anchor.exemption {
        codeflow_core::workgraph::work_start::check_secret_scan_exemption_admission
    } else {
        codeflow_core::workgraph::work_start::check_work_admission
    };
    match admission(root, task_id, &target, branch, head) {
        Ok(report) => {
            if report.work_type.as_deref() == Some("spike") && !branch.starts_with("spike/") {
                spike_paths(task_id, files, tagged);
            }
        }
        Err(error) if super::work_start_reader_error(&error) => {
            tagged.push(super::TaggedViolation {
                sha: None,
                violation: super::tracking_state_violation(error),
            });
        }
        Err(_) if anchor.own_branch => {}
        Err(error) => {
            let remedy = error.admission_remedy(&target, task_id);
            anchor_failure(tagged, anchor.level, error.to_string(), remedy);
        }
    }
}

/// Imported records keep their proven source; new records belong to this task.
fn task_record_additions(
    root: &Path,
    task_id: &str,
    anchor: Anchor<'_>,
    changes: &[(String, GitName)],
    tagged: &mut Vec<super::TaggedViolation>,
) {
    let imported_paths = match codeflow_core::workgraph::acceptance::imported_record_paths(
        root,
        anchor.base,
        anchor.head,
    ) {
        Ok(paths) => paths,
        Err(error) => {
            push(
                tagged,
                codeflow_core::workgraph::acceptance::IMPORT_RULE,
                error,
                "fetch and verify the named source history before classifying imported records",
            );
            return;
        }
    };
    // Matched as bytes: an added record whose name is not valid UTF-8 is
    // never this task's own record, so it counts against the task.
    let added_records: Vec<&GitName> = changes
        .iter()
        .filter(|(status, _)| status == "A")
        .map(|(_, path)| path)
        .filter(|path| is_added_work_record(path.bytes()))
        .filter(|path| {
            !imported_paths
                .iter()
                .any(|imported| imported.as_bytes() == path.bytes())
        })
        .collect();
    if added_records.iter().any(|path| {
        path.rule_text()
            .map_or(true, |path| !is_record_of(path, task_id))
    }) || (added_records.len() > 1)
    {
        push_one_task(
            tagged,
            anchor.one_task,
            "a task PR may add only its own standalone task record; put the other records in the epic amendment".into(),
        );
    }
    if !anchor.exemption
        && changes
            .iter()
            .any(|(_, path)| !is_added_work_record(path.bytes()))
    {
        match sibling_completions(root, task_id, anchor, &imported_paths) {
            Ok((own, siblings)) => {
                // 4.3.1 refused two closeouts in one request at the
                // `git.work_records` level, since each changed the result
                // the other's review named. It took a sibling's alone.
                let level = if own {
                    anchor.records
                } else {
                    PolicyLevel::Warn
                };
                for sibling in siblings {
                    let message = format!("the request for {task_id} also completes {sibling}");
                    if level == PolicyLevel::Block {
                        push(
                            tagged,
                            "work.one_task",
                            message,
                            "give the sibling a pull request of its own, or merge the finished tasks into the epic's integration line and send the line in one pull request",
                        );
                    } else {
                        push_one_task(tagged, level, message);
                    }
                }
            }
            Err(error) => push(
                tagged,
                "work.one_task",
                format!("cannot check which tasks this request completes: {error}"),
                "make the base and head records readable, then check the pull request again",
            ),
        }
    }
}

/// Whether a task request that also changes work completes its own task,
/// and the other tasks it completes. Record-only closeouts and records imported from proven history keep
/// their existing review and acceptance checks.
fn sibling_completions(
    root: &Path,
    task_id: &str,
    anchor: Anchor<'_>,
    imported_paths: &[String],
) -> Result<(bool, Vec<String>), String> {
    let repo = git2::Repository::discover(root).map_err(|error| error.to_string())?;
    let mut candidates = Graph::from_revision(&repo, anchor.head)?;
    candidates.records.retain(|_, record| {
        record.kind == RecordKind::Task
            && record.status == "complete"
            && !imported_paths.contains(&record.path)
    });
    let mut completed = task_completions_in_range(&repo, anchor.base, anchor.head, &candidates)?;
    let all = completed.len();
    completed.retain(|id| id != task_id);
    Ok((completed.len() < all, completed))
}

/// A spike outside its scope blocks even when the tracking state cannot be
/// read (R-64, R-22): the classification stops at that refusal, so a
/// `spike/` branch's paths are judged here. Its task record cannot be read,
/// so only findings under `docs/research/` count as inside the scope. A
/// tracking state that reads (on or off) leaves this to the classification.
fn unread_spike_scope(
    root: &Path,
    branch: &str,
    range: Option<&Range<'_>>,
    tagged: &mut Vec<super::TaggedViolation>,
) {
    if !branch.starts_with("spike/") || tracking_on(root, range).is_ok() {
        return;
    }
    let Some(range) = range else {
        return;
    };
    // A range that cannot be listed leaves nothing to judge; the tracking
    // state refusal already blocks the run.
    let Ok(changes) = range_changes(root, range.base, range.head) else {
        return;
    };
    if let Some((_, path)) = changes.iter().find(|(_, path)| {
        path.rule_text()
            .map_or(true, |path| !path.starts_with("docs/research/"))
    }) {
        push(
            tagged,
            RULE,
            format!(
                "spike branch '{}' changes {}; the tracking state cannot be read, so its task record is unknown, and a spike lands only findings under docs/research/ and its own record",
                codeflow_core::git::display_text(branch),
                path.display()
            ),
            "move the product change to a task of its own",
        );
    }
}

fn spike_paths(task_id: &str, files: &[GitName], tagged: &mut Vec<super::TaggedViolation>) {
    // A name that is not valid UTF-8 is never a spike path.
    if let Some(path) = files.iter().find(|path| {
        path.rule_text()
            .map_or(true, |path| !is_spike_path(path, task_id))
    }) {
        push(
            tagged,
            RULE,
            format!("spike {task_id} changes {}; a spike lands only findings under docs/research/ and its own record", path.display()),
            "move the product change to a task of its own",
        );
    }
}

/// A range touching the adopter-facing path set belongs to a task with a
/// journey criterion or one serving its epic's journey (R-53), at the
/// `git.work_records` level. The task is read at the head. A range with no
/// task (`task_id` empty) blocks: 4.3.1 refused it as unclassified.
fn journey(
    root: &Path,
    git: &GitPolicy,
    task_id: &str,
    head: &str,
    files: &[String],
    tagged: &mut Vec<super::TaggedViolation>,
) {
    let project = match ProjectPaths::load(root) {
        Ok(project) => project,
        Err(error) => {
            push(tagged, RULE, error, HINT);
            return;
        }
    };
    let sets = path_sets();
    // `journey_paths` refuses a name that is not UTF-8 before this point
    // (`acceptance::rule_name`), so every name here is matched as text.
    let Some((path, member)) = files.iter().find_map(|path| {
        sets.adopter_facing_member(path, &project)
            .map(|member| (path, member))
    }) else {
        return;
    };
    if task_id.is_empty() {
        push(
            tagged,
            JOURNEY_RULE,
            format!("{path} is {member}; the change needs a task with a journey criterion"),
            "name a task with a `(journey)` criterion on the `Task:` line",
        );
        return;
    }
    let message = match journey_requirement_at(root, head, task_id) {
        Ok(problem) => problem.map(|problem| format!("{problem} ({path} is {member})")),
        Err(error) => Some(format!("cannot read the task at the head: {error}")),
    };
    if let Some(message) = message {
        tagged.push(super::TaggedViolation {
            sha: None,
            violation: Violation::new(
                JOURNEY_RULE,
                git.work_records_level(),
                message,
                codeflow_core::remedy::JOURNEY_CRITERION
                    .with(&[("path", &format!("project-management/tasks/{task_id}.md"))]),
            ),
        });
    }
}

/// Whether an added path is a work record a task pull request may not add
/// beyond its own: Markdown under `project-management/`, except the record
/// templates and operator feedback items (`FB-NNN.md` and the index
/// directly in the feedback directory), which are not work records and
/// whose ids the registry merge rule binds (TSK-241). Matched as bytes: a
/// name that is not valid UTF-8 is never a feedback item, whose names are
/// ASCII, so it stays a work record (issue 79).
fn is_added_work_record(path: impl AsRef<[u8]>) -> bool {
    let bytes = path.as_ref();
    bytes.starts_with(b"project-management/")
        && bytes.len() >= 3
        && bytes[bytes.len() - 3..].eq_ignore_ascii_case(b".md")
        && !bytes.starts_with(b"project-management/templates/")
        && !std::str::from_utf8(bytes).is_ok_and(codeflow_core::feedback::is_feedback_path)
}

fn is_record_of(path: &str, task_id: &str) -> bool {
    path.starts_with("project-management/")
        && path
            .rsplit('/')
            .next()
            .is_some_and(|file| file == format!("{task_id}.md"))
}

/// Every path the range changes, from the merge-base of `base` and `head`
/// to `head`, with its status: one tree diff, so a change made while
/// resolving a merge counts, a rename is both its sides, and paths are read
/// NUL-delimited without display quoting. A failure is an error, never an
/// empty range.
pub(super) fn range_changes(
    root: &Path,
    base: &str,
    head: &str,
) -> Result<Vec<(String, GitName)>, String> {
    parse_name_status(&name_status(root, base, head)?)
}

/// The raw `git diff -z --name-status` output for the net change from
/// `base` to `head`.
fn name_status(root: &Path, base: &str, head: &str) -> Result<Vec<u8>, String> {
    let out = codeflow_core::workgraph::history::command()
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotePath=false",
            "diff",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--name-status",
            &format!("{base}...{head}"),
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

fn parse_name_status(stdout: &[u8]) -> Result<Vec<(String, GitName)>, String> {
    Ok(parse_name_status_raw(stdout)?
        .into_iter()
        .map(|(status, path)| (status, GitName::from_bytes(&path)))
        .collect())
}

/// Each change as its status and the raw name git printed.
fn parse_name_status_raw(stdout: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut fields = stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut changes = Vec::new();
    while let Some(status) = fields.next() {
        // OS text rule (issue 79): a status is git's own ASCII letter, so
        // one that is not valid UTF-8 makes the output unreadable. A path is
        // kept as git's exact bytes; each rule that needs text judges a
        // name that is not valid UTF-8 the strict way, and none reads a
        // lossy spelling, which could match a pattern the real bytes do not.
        let status = std::str::from_utf8(status)
            .map_err(|_| "git diff printed a status that is not valid UTF-8".to_string())?
            .to_string();
        let path = fields
            .next()
            .ok_or_else(|| format!("git diff output ends after status {status}"))?;
        changes.push((status, path.to_vec()));
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r22_repo(malformed_record: bool) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        if malformed_record {
            std::fs::create_dir_all(dir.path().join("project-management/tasks")).unwrap();
            std::fs::write(
                dir.path().join("project-management/tasks/TSK-002.md"),
                b"\xff",
            )
            .unwrap();
        }
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "test",
            ],
        ] {
            assert!(codeflow_core::git::command()
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let output = codeflow_core::git::command()
            .arg("-C")
            .arg(dir.path())
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let head = String::from_utf8(output.stdout).unwrap().trim().to_string();
        (dir, head)
    }

    #[test]
    fn r22_tracking_reader_failures_block_own_and_other_branches() {
        for malformed_record in [false, true] {
            let (dir, head) = r22_repo(malformed_record);
            if !malformed_record {
                std::fs::write(dir.path().join(".git/refs/heads/main"), "invalid ref\n").unwrap();
            }
            for own_branch in [false, true] {
                let mut tagged = Vec::new();
                tracked(
                    dir.path(),
                    "TSK-001",
                    Anchor {
                        exemption: false,
                        own_branch,
                        level: PolicyLevel::Off,
                        records: PolicyLevel::Block,
                        one_task: PolicyLevel::Block,
                        branch: "task/TSK-001-test",
                        base: &head,
                        head: &head,
                    },
                    &[],
                    &[],
                    &mut tagged,
                );
                assert!(
                    tagged
                        .iter()
                        .any(|finding| finding.violation.rule == "work.tracking_state"
                            && (finding.violation.level == PolicyLevel::Block)),
                    "own={own_branch}, malformed={malformed_record}"
                );
            }
        }
    }

    /// A `spike/` branch with `file` committed on it, cut from `main`.
    /// Returns the repository, the base and the head.
    fn spike_repo(file: &str) -> (tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = codeflow_core::git::command()
                .arg("-C")
                .arg(dir.path())
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "--allow-empty", "-qm", "chore: start"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["switch", "-q", "-c", "spike/TSK-001-test"]);
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "docs: a spike change"]);
        let head = git(&["rev-parse", "HEAD"]);
        (dir, base, head)
    }

    /// R-22: a spike outside its scope blocks also when the tracking state
    /// cannot be read. That refusal stops the classification before the
    /// class is known, so `dispatch`, where the spike scope is decided now,
    /// judges the spike's paths itself: on the branch's own task and on a
    /// body that names another, a product path blocks with the spike
    /// finding, while findings under `docs/research/` add none.
    #[test]
    fn r22_spike_branch_scope_survives_unreadable_tracking_state() {
        for (file, outside) in [("src/lib.rs", true), ("docs/research/notes.md", false)] {
            for body in ["Task: TSK-001\n", "Task: TSK-002\n"] {
                let (dir, base, head) = spike_repo(file);
                // `.codeflow` as a file: the tracking state cannot be read.
                std::fs::write(dir.path().join(".codeflow"), "not a directory\n").unwrap();
                let range = Range {
                    base: &base,
                    head: &head,
                    target: "main",
                };
                let mut tagged = Vec::new();
                let mut ran = Vec::new();
                let class = dispatch(
                    dir.path(),
                    &GitPolicy::default(),
                    body,
                    "spike/TSK-001-test",
                    Some(&range),
                    None,
                    None,
                    &mut tagged,
                    &mut ran,
                );
                assert!(class.is_none(), "{file} {body}");
                assert!(
                    tagged
                        .iter()
                        .any(|finding| finding.violation.rule == "work.tracking_state"
                            && finding.violation.level == PolicyLevel::Block),
                    "{file} {body}"
                );
                let spike = tagged.iter().any(|finding| {
                    finding.violation.rule == RULE
                        && finding
                            .violation
                            .message
                            .contains("a spike lands only findings")
                        && finding.violation.level == PolicyLevel::Block
                });
                assert_eq!(spike, outside, "{file} {body}");
            }
        }
    }

    #[test]
    fn r22_absent_task_and_research_only_spike_keep_existing_policy_levels() {
        let (dir, head) = r22_repo(false);
        for own_branch in [false, true] {
            let mut tagged = Vec::new();
            tracked(
                dir.path(),
                "TSK-001",
                Anchor {
                    exemption: false,
                    own_branch,
                    level: PolicyLevel::Off,
                    records: PolicyLevel::Block,
                    one_task: PolicyLevel::Block,
                    branch: "spike/TSK-001-test",
                    base: &head,
                    head: &head,
                },
                &["docs/research/findings.md".into()],
                &[],
                &mut tagged,
            );
            assert!(tagged
                .iter()
                .all(|finding| !(finding.violation.level == PolicyLevel::Block)));
            assert!(tagged
                .iter()
                .all(|finding| finding.violation.rule != "work.tracking_state"));
        }
    }

    #[test]
    fn r15_root_branch_preserves_unicode_whitespace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            dir.path().join(".codeflow/policy.json"),
            br#"{"git":{"root_branch":"release\u00a0"}}"#,
        )
        .unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["add", ".codeflow/policy.json"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "test",
            ],
        ] {
            assert!(codeflow_core::git::command()
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        assert_eq!(
            root_branch_at(dir.path(), "HEAD").unwrap().as_deref(),
            Some("release\u{a0}")
        );
    }

    /// Issue 79: a changed path that is not valid UTF-8 is listed as its
    /// exact bytes, never as a lossy spelling of another, and never makes
    /// the range unreadable.
    #[test]
    fn a_changed_path_that_is_not_utf8_is_listed_as_its_bytes() {
        let ok = parse_name_status(b"M\0docs/a.md\0").unwrap();
        assert_eq!(ok, [("M".to_string(), GitName::from_text("docs/a.md"))]);
        let odd = parse_name_status(b"M\0docs/caf\xe9.md\0").unwrap();
        assert_eq!(odd[0].1.bytes(), b"docs/caf\xe9.md");
        assert!(parse_name_status(b"\xff\0docs/a.md\0").is_err());
    }

    /// Round 23: a name that is not valid UTF-8 is judged the strict way by
    /// every rule that reads paths as text: it is never a spike path, never
    /// a task's own record, and the journey rule's path listing refuses it
    /// (`acceptance::rule_name`), so it never passes as no adopter path.
    #[test]
    fn r23_odd_names_are_judged_strictly_by_path_rules() {
        let odd = GitName::from_bytes(b"docs/research/caf\xe9.md");
        let plain = GitName::from_text("docs/research/cafe.md");
        let mut tagged = Vec::new();
        spike_paths("TSK-001", std::slice::from_ref(&plain), &mut tagged);
        assert!(tagged.is_empty(), "the control is a spike path");
        spike_paths("TSK-001", std::slice::from_ref(&odd), &mut tagged);
        assert_eq!(tagged.len(), 1);
        assert!(tagged[0].violation.message.contains(r"caf\xe9.md"));

        let dir = tempfile::tempdir().unwrap();
        let mut tagged = Vec::new();
        let plain_text = plain.rule_text().unwrap().to_string();
        journey(
            dir.path(),
            &GitPolicy::default(),
            "TSK-001",
            "HEAD",
            &[plain_text],
            &mut tagged,
        );
        assert!(tagged.is_empty(), "the control is no adopter-facing path");
        assert_eq!(
            codeflow_core::workgraph::acceptance::rule_name(plain.bytes()).as_deref(),
            Ok("docs/research/cafe.md")
        );
        assert!(
            codeflow_core::workgraph::acceptance::rule_name(odd.bytes()).is_err(),
            "an odd name refuses the journey listing"
        );
    }

    fn no_problem(_: &str) -> Option<String> {
        None
    }

    /// The path rule alone, for a project whose product is `src/**`; the
    /// managed block and links need a repository (`planning_amendment`).
    fn path_problem(files: &[GitName]) -> Option<String> {
        let project = ProjectPaths {
            product: vec!["src/**".to_string()],
            watched: Vec::new(),
            document_indexes: Vec::new(),
        };
        files
            .iter()
            .find(|path| {
                codeflow_core::workgraph::classify::amendment_path(
                    path.rule_text().unwrap(),
                    &project,
                )
                .is_none()
            })
            .map(|path| {
                format!(
                    "a planning-only pull request touches a path outside the admitted set: {path}"
                )
            })
    }

    fn input<'a>(body: &'a str, branch: &'a str, files: &'a [GitName]) -> Input<'a> {
        Input {
            body,
            branch,
            files,
            branch_task: None,
            epic_line: None,
            root_branch: false,
            amendment_problem: &path_problem,
            epic_problem: &no_problem,
            main_sync: &no_sync,
            one_task: PolicyLevel::Block,
        }
    }

    /// The operator's decision of 2026-12-23: more than one task in a pull
    /// request, or another than its branch, is noted and the work goes on,
    /// judged by one task. A body that names nothing is still refused where
    /// the branch names nothing either, and so is a secret-scan exemption.
    #[test]
    fn at_warn_a_fault_of_the_task_line_is_noted_and_one_task_is_judged() {
        let code = paths(&["src/lib.rs"]);
        let tracked = |id: &str| Class::Tracked { task_id: id.into() };
        for (body, branch_task, judged) in [
            ("Task: TSK-002", Some("TSK-001"), "TSK-001"),
            ("Task: TSK-002\nTask: TSK-001", Some("TSK-001"), "TSK-001"),
            ("Task: TSK-002, TSK-001", Some("TSK-001"), "TSK-001"),
            ("Task: EPC-001", Some("TSK-001"), "TSK-001"),
            ("Task: a small fix", Some("TSK-001"), "TSK-001"),
            ("", Some("TSK-001"), "TSK-001"),
            ("Task: TSK-002\nTask: TSK-003", None, "TSK-002"),
            ("Task: TSK-002, TSK-003", None, "TSK-002"),
        ] {
            let mut warned = input(body, "feat/work", &code);
            warned.branch_task = branch_task.map(String::from);
            assert!(classify(&warned).is_err(), "at block: {body:?}");
            assert_eq!(one_task_note(&warned), None, "at block: {body:?}");
            warned.one_task = PolicyLevel::Warn;
            assert_eq!(classify(&warned), Ok(tracked(judged)), "{body:?}");
            let note = one_task_note(&warned).unwrap_or_else(|| panic!("no note: {body:?}"));
            for named in ["TSK-002", "TSK-003", "a small fix"] {
                assert!(!note.contains(named), "{body:?} repeated: {note}");
            }
        }
        // The one right line is no fault.
        let mut right = input("Task: TSK-001", "task/TSK-001-work", &code);
        right.branch_task = Some("TSK-001".into());
        right.one_task = PolicyLevel::Warn;
        assert_eq!(one_task_note(&right), None);
        assert_eq!(classify(&right), Ok(tracked("TSK-001")));
        // Nothing named anywhere: no check could be bound to any work.
        for body in ["", "Task:", "Task: TSK-NNN", "Task: a small fix"] {
            let mut nothing = input(body, "feat/work", &code);
            nothing.one_task = PolicyLevel::Warn;
            assert!(classify(&nothing).is_err(), "{body:?}");
        }
        // What the secret scan lets through keeps the strict form.
        let ignore = paths(&[".gitleaksignore"]);
        let mut exemption = input("Task: TSK-002", "task/TSK-001-work", &ignore);
        exemption.branch_task = Some("TSK-001".into());
        exemption.one_task = PolicyLevel::Warn;
        assert!(classify(&exemption).is_err());
        assert_eq!(one_task_note(&exemption), None);
    }

    fn no_sync(_: &str) -> SyncProof {
        None
    }

    fn planning(epics: &[&str]) -> Class {
        Class::PlanningOnly {
            epics: epics.iter().map(ToString::to_string).collect(),
        }
    }

    fn paths(list: &[&str]) -> Vec<GitName> {
        list.iter().map(|path| GitName::from_text(path)).collect()
    }

    /// TSK-241: a task pull request may add operator feedback items beside
    /// its own record; any other added record is still refused.
    #[test]
    fn a_task_pr_may_add_feedback_items_but_no_other_record() {
        assert!(is_added_work_record("project-management/tasks/TSK-002.md"));
        assert!(is_added_work_record("project-management/epics/EPC-001.md"));
        assert!(is_added_work_record("project-management/specs/SPC-001.md"));
        assert!(!is_added_work_record(
            "project-management/feedback/FB-001.md"
        ));
        assert!(!is_added_work_record(
            "project-management/feedback/INDEX.md"
        ));
        assert!(!is_added_work_record(
            "project-management/templates/feedback.md"
        ));
        assert!(is_added_work_record(
            "project-management/feedbackx/TSK-001.md"
        ));
        // Only canonical items and the index directly in the directory.
        for smuggled in [
            "project-management/feedback/archive/TSK-002.md",
            "project-management/feedback/TSK-002.md",
            "project-management/feedback/FB-1.md",
            "project-management/feedback/FB-001.MD",
            "project-management/feedback/notes.md",
            "project-management/feedback/archive/INDEX.md",
        ] {
            assert!(is_added_work_record(smuggled), "{smuggled}");
        }
    }

    #[test]
    fn task_grammar_requires_one_named_matching_class() {
        let code = paths(&["src/lib.rs"]);
        let records = paths(&["docs/plan/next.md"]);
        assert_eq!(
            task_lines("<!-- Task: TSK-001 -->\n```\nTask: TSK-002\n```\n- Task: `TSK-003`"),
            [TaskLine::Tracked("TSK-003".into())]
        );
        assert_eq!(
            classify(&input("Task: EPC-001", "plan/next", &records)),
            Ok(planning(&["EPC-001"]))
        );
        assert!(classify(&input("Task: EPC-001", "plan/next", &code)).is_err());
        for body in [
            "",
            "Task:",
            "Task: none: typo",
            "Task: TSK-001\nTask: TSK-002",
            "Task: `TSK-NNN | EPC-NNN | <unit name>`",
        ] {
            assert!(
                classify(&input(body, "fix/change", &records)).is_err(),
                "{body}"
            );
        }
        let mut mismatch = input("Task: TSK-002", "task/TSK-001-work", &code);
        mismatch.branch_task = Some("TSK-001".into());
        assert!(classify(&mismatch).is_err());
        let mut line = input("Task: EPC-001", "integration/EPC-001-work", &code);
        line.epic_line = Some(Ok("EPC-001".into()));
        assert_eq!(classify(&line), Ok(Class::EpicLine("EPC-001".into())));
        let mut root = input(
            "",
            codeflow_core::root_checkout::WORKSPACE_ROOT_BRANCH,
            &code,
        );
        root.root_branch = true;
        assert_eq!(
            classify(&root),
            Ok(Class::RootBranch(
                codeflow_core::root_checkout::WORKSPACE_ROOT_BRANCH.into()
            ))
        );
    }

    /// TSK-229 AC-1, AC-2, AC-4: one amendment names several epics and
    /// carries its instruction text; a task id never takes a list.
    #[test]
    fn a_planning_amendment_names_several_epics() {
        let carried = paths(&[
            "project-management/tasks/TSK-001.md",
            "docs/plan/plan.md",
            "docs/reading.md",
            "AGENTS.md",
        ]);
        assert_eq!(
            task_lines("Task: EPC-001, EPC-002"),
            [TaskLine::Epics(vec!["EPC-001".into(), "EPC-002".into()])]
        );
        assert_eq!(
            classify(&input("Task: EPC-001, EPC-002", "plan/next", &carried)),
            Ok(planning(&["EPC-001", "EPC-002"]))
        );
        assert_eq!(
            classify(&input("Task: `EPC-001,EPC-002`", "plan/next", &carried)),
            Ok(planning(&["EPC-001", "EPC-002"]))
        );
        for body in [
            "Task: TSK-001, TSK-002",
            "Task: EPC-001, TSK-002",
            "Task: EPC-001, EPC-001",
            "Task: EPC-001,",
            "Task: EPC-001 EPC-002",
        ] {
            assert!(
                classify(&input(body, "plan/next", &carried)).is_err(),
                "{body}"
            );
        }
        assert!(
            classify(&input("Task: TSK-001, TSK-002", "plan/next", &carried))
                .unwrap_err()
                .contains("a task id never takes a list")
        );
        let block = |_: &[GitName]| Some(amendment::MANAGED_BLOCK_CHANGED.to_string());
        let mut changed = input("Task: EPC-001, EPC-002", "plan/next", &carried);
        changed.amendment_problem = &block;
        assert!(classify(&changed)
            .unwrap_err()
            .contains("managed block of AGENTS.md"));
        let claude_settings = [".claude", "settings.json"].join("/");
        let policy = [".codeflow", "policy.json"].join("/");
        for path in ["src/lib.rs", "CLAUDE.md", &claude_settings, &policy] {
            let files = paths(&["docs/plan/plan.md", path]);
            let refused = classify(&input("Task: EPC-001, EPC-002", "plan/next", &files));
            assert!(
                refused
                    .as_ref()
                    .unwrap_err()
                    .contains(&format!("touches a path outside the admitted set: {path}")),
                "{path}: {refused:?}"
            );
        }
        let cancelled = |epic: &str| (epic == "EPC-002").then(|| format!("{epic} is cancelled"));
        let mut named = input("Task: EPC-001, EPC-002", "plan/next", &carried);
        named.epic_problem = &cancelled;
        assert_eq!(classify(&named), Err("EPC-002 is cancelled".into()));
        let mut line = input(
            "Task: EPC-001, EPC-002",
            "integration/EPC-001-work",
            &carried,
        );
        line.epic_line = Some(Ok("EPC-001".into()));
        assert!(classify(&line).unwrap_err().contains("lands one epic"));
    }

    #[test]
    fn only_the_named_root_branch_goes_without_a_task_line() {
        let code = paths(&["src/lib.rs"]);
        // Another integration/ head, or the root's name when the target's
        // policy does not name it, still needs its unit.
        assert!(classify(&input(
            "",
            codeflow_core::root_checkout::WORKSPACE_ROOT_BRANCH,
            &code
        ))
        .unwrap_err()
        .contains("no `Task:` line"));
        // The root branch is no epic line, so an epic name does not fit it.
        let mut named = input(
            "Task: EPC-001",
            codeflow_core::root_checkout::WORKSPACE_ROOT_BRANCH,
            &code,
        );
        named.root_branch = true;
        assert!(classify(&named)
            .unwrap_err()
            .contains("not a verified epic line"));
    }

    #[test]
    fn range_paths_are_read_nul_delimited_without_quoting() {
        let out = b"M\0src/\xcf\x80.rs\0A\0.claude/a\tb.md\0D\0src/old.rs\0A\0lib/new.rs\0";
        assert_eq!(
            parse_name_status(out).unwrap(),
            [
                ("M".to_string(), GitName::from_text("src/\u{3c0}.rs")),
                ("A".to_string(), GitName::from_text(".claude/a\tb.md")),
                ("D".to_string(), GitName::from_text("src/old.rs")),
                ("A".to_string(), GitName::from_text("lib/new.rs")),
            ]
        );
        assert!(parse_name_status(b"M\0").is_err());
    }
}
