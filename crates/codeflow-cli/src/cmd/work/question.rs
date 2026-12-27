//! The answer form of `work start` (TSK-1796): `--no-fetch` judges from what
//! this clone already holds and writes nothing, and `--json` prints one
//! `work-start/v1` document on stdout on every path, a refusal included.
//!
//! The document answers the three questions another program asks before it
//! starts a task: `delivery` (the task's records allow it to start), `place`
//! (this folder and branch are where it happens) and `proof` (the target
//! line, its way to `main` and who merges it). Each answer is `yes`, `no` or
//! `unknown`, and `unknown` never counts as yes. Every question is answered
//! before the verdict, so one refusal names everything that is missing.
//!
//! Exit codes are part of the contract: [`EXIT_READY`], [`EXIT_REFUSED`],
//! [`EXIT_ERROR`] and [`EXIT_UNKNOWN`].

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use codeflow_core::hooks::policy::Policy;
use codeflow_core::hooks::PolicyLevel;
use codeflow_core::validate::validate_workgraph;
use codeflow_core::workgraph::held_copy::{held_copy, HeldCopy};
use codeflow_core::workgraph::lifecycle::Graph;
use codeflow_core::workgraph::readiness;
use codeflow_core::workgraph::work_start::{
    self, EpicLineBinding, NotReady, ReviewedPin, WorkStartError,
};
use codeflow_core::workgraph::{
    declared_work_target, durable_work_tracking_enabled, resolve_work_target_checked,
};
use git2::Repository;
use serde_json::{json, Value};

/// The name and version of the document's shape.
pub const SCHEMA: &str = "work-start/v1";
/// All three questions are answered yes.
pub const EXIT_READY: i32 = 0;
/// At least one question is answered no.
pub const EXIT_REFUSED: i32 = 1;
/// The command could not judge at all: a usage error or an unreadable
/// working directory. The document says why.
pub const EXIT_ERROR: i32 = 2;
/// No question is answered no, and at least one is unknown.
pub const EXIT_UNKNOWN: i32 = 3;

/// The most workgraph findings one reason quotes.
const QUOTED_FINDINGS: usize = 5;

/// One answer: `yes`, `no` or `unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Yes,
    No,
    Unknown,
}

impl Said {
    fn as_str(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::No => "no",
            Self::Unknown => "unknown",
        }
    }
}

/// One question's answer with its code, reason and the command that clears it.
#[derive(Debug, Clone)]
struct Answer {
    said: Said,
    code: &'static str,
    reason: String,
    next: Option<String>,
}

impl Answer {
    fn yes(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            said: Said::Yes,
            code,
            reason: reason.into(),
            next: None,
        }
    }

    fn no(code: &'static str, reason: impl Into<String>, next: Option<String>) -> Self {
        Self {
            said: Said::No,
            code,
            reason: reason.into(),
            next,
        }
    }

    fn unknown(code: &'static str, reason: impl Into<String>, next: Option<String>) -> Self {
        Self {
            said: Said::Unknown,
            code,
            reason: reason.into(),
            next,
        }
    }

    fn not_judged(why: &str) -> Self {
        Self::unknown("not_judged", format!("not judged: {why}"), None)
    }

    fn json(&self) -> Value {
        json!({
            "answer": self.said.as_str(),
            "code": self.code,
            "reason": self.reason,
            "next": self.next,
        })
    }
}

/// The findings of one question: the first `no` wins, else the first
/// `unknown`, else its `yes`.
#[derive(Debug, Default)]
struct Question {
    found: Vec<Answer>,
}

impl Question {
    fn push(&mut self, answer: Answer) {
        self.found.push(answer);
    }

    fn settle(&self, yes: Answer) -> Answer {
        self.found
            .iter()
            .find(|a| a.said == Said::No)
            .or_else(|| self.found.iter().find(|a| a.said == Said::Unknown))
            .cloned()
            .unwrap_or(yes)
    }
}

/// A branch as this clone holds it, with its age at `now`.
fn copy_json(copy: &HeldCopy, now: u64) -> Value {
    let (age, basis) = copy.age(now);
    json!({
        "name": copy.name,
        "ref": copy.commit.as_ref().map(|_| &copy.reference),
        "commit": copy.commit,
        "known": copy.commit.is_some(),
        "updated_at": copy.updated_at.map(codeflow_core::registry::rfc3339_from_epoch_secs),
        "last_fetch_at": copy.fetched_at.map(codeflow_core::registry::rfc3339_from_epoch_secs),
        "last_fetch_named_it": copy.fetch_named_it,
        "age_seconds": age,
        "age_basis": basis,
        // The time the age counts from: the FETCH_HEAD file time or the
        // time in the newest reflog entry.
        "age_measured_from": HeldCopy::measured_from(basis),
        "age_problem": copy.age_problem,
        "remote": copy.remote,
    })
}

/// What this clone holds of `name`; a read failure is an unknown answer to
/// `proof`, never a missing copy.
fn read_copy(j: &mut Judged, repo: &Repository, name: &str) -> Option<HeldCopy> {
    match held_copy(repo, name) {
        Ok(copy) => Some(copy),
        Err(error) => {
            j.proof.push(Answer::unknown(
                "copy_unreadable",
                format!("the copy of '{name}' cannot be read: {error}"),
                None,
            ));
            None
        }
    }
}

/// Everything the document reports.
#[derive(Debug, Default)]
struct Judged {
    task_id: String,
    no_fetch: bool,
    /// Whether a fetch ran; `None` when one failed part of the way.
    fetched: Option<bool>,
    /// Whether this run wrote: a fetch or a renewed claim base; `None` when
    /// a step that writes failed part of the way or the run timed out.
    wrote: Option<bool>,
    error: Option<String>,
    folder: Option<PathBuf>,
    repository: Option<bool>,
    main_folder: Option<bool>,
    changes: Option<usize>,
    branch: Option<String>,
    target: Option<String>,
    target_copy: Option<HeldCopy>,
    main_copy: Option<HeldCopy>,
    way_to_main: Option<&'static str>,
    merge_role: Option<&'static str>,
    planning_level: Option<&'static str>,
    records_at: Option<String>,
    base_note: Option<String>,
    epic: Option<String>,
    task: Option<Value>,
    other_branches: Vec<String>,
    other_branches_problem: Option<String>,
    delivery: Question,
    place: Question,
    proof: Question,
}

/// The three settled answers, in order.
struct Settled {
    delivery: Answer,
    place: Answer,
    proof: Answer,
}

impl Judged {
    fn settled(&self) -> Settled {
        Settled {
            delivery: self.delivery.settle(Answer::yes(
                "ready",
                format!(
                    "{} may start: its records hold, its status allows a start and its predecessors are complete",
                    self.task_id
                ),
            )),
            place: self.place.settle(Answer::yes(
                "fits",
                format!(
                    "{} is a clean linked worktree on {}",
                    self.folder
                        .as_deref()
                        .map_or_else(String::new, codeflow_core::git::display_path),
                    self.branch.as_deref().unwrap_or_default()
                ),
            )),
            proof: self.proof.settle(Answer::yes(
                "fits",
                format!(
                    "{} reaches main by {}; the {} merges it",
                    self.target.as_deref().unwrap_or_default(),
                    self.way_to_main.unwrap_or_default(),
                    self.merge_role.unwrap_or_default()
                ),
            )),
        }
    }

    fn verdict(&self, settled: &Settled) -> (&'static str, i32) {
        if self.error.is_some() {
            return ("error", EXIT_ERROR);
        }
        let all = [&settled.delivery, &settled.place, &settled.proof];
        if all.iter().any(|a| a.said == Said::No) {
            ("refused", EXIT_REFUSED)
        } else if all.iter().any(|a| a.said == Said::Unknown) {
            ("unknown", EXIT_UNKNOWN)
        } else {
            ("ready", EXIT_READY)
        }
    }

    fn message(&self, settled: &Settled, verdict: &str) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if verdict == "ready" {
            return format!(
                "{} is ready on {} -> {}",
                self.task_id,
                self.branch.as_deref().unwrap_or_default(),
                self.target.as_deref().unwrap_or_default()
            );
        }
        [
            ("delivery", &settled.delivery),
            ("place", &settled.place),
            ("proof", &settled.proof),
        ]
        .iter()
        .map(|(name, a)| match a.said {
            Said::Yes => format!("{name}: yes"),
            _ => format!("{name}: {} ({}: {})", a.said.as_str(), a.code, a.reason),
        })
        .collect::<Vec<_>>()
        .join("; ")
    }

    fn document(&self) -> (Value, i32) {
        let settled = self.settled();
        let (verdict, code) = self.verdict(&settled);
        let now = now_secs();
        let doc = json!({
            "schema": SCHEMA,
            "codeflow_version": env!("CARGO_PKG_VERSION"),
            "ok": verdict == "ready",
            "verdict": verdict,
            "exit_code": code,
            "message": self.message(&settled, verdict),
            "fetched": self.fetched,
            "wrote": self.wrote,
            // Not read at all: whether the task exists is not known.
            "task": self.task.clone().unwrap_or_else(|| json!({"id": self.task_id, "found": null})),
            "folder": {
                "path": self.folder.as_deref().map(codeflow_core::git::display_path),
                "repository": self.repository,
                "main_folder": self.main_folder,
                "clean": self.changes.map(|n| n == 0),
                "changes": self.changes,
            },
            "branch": self.branch,
            "target_branch": self.target,
            "target": self.target_copy.as_ref().map(|c| copy_json(c, now)),
            "main": self.main_copy.as_ref().map_or_else(
                || json!({"known": false}),
                |c| copy_json(c, now),
            ),
            "way_to_main": self.way_to_main,
            "merge_role": self.merge_role,
            "main_merge_role": "operator",
            "epic": self.epic,
            "records_at": self.records_at,
            "base_note": self.base_note,
            "planning_level": self.planning_level,
            // Not known to be open or landed: no landing is judged here.
            "other_branches": self.other_branches,
            "other_branches_problem": self.other_branches_problem,
            "questions": {
                "delivery": settled.delivery.json(),
                "place": settled.place.json(),
                "proof": settled.proof.json(),
            },
        });
        (doc, code)
    }

    /// The text form: one line per entry, each value shown escaped.
    fn text(&self) -> (Vec<String>, i32) {
        let settled = self.settled();
        let (verdict, code) = self.verdict(&settled);
        let mut lines = vec![format!(
            "work start: {} {verdict}{}",
            self.task_id,
            if self.no_fetch {
                " (read only: nothing fetched, nothing written)"
            } else {
                ""
            }
        )];
        if let Some(error) = &self.error {
            lines.push(format!("  error: {}", crate::cmd::shown(error)));
        }
        for (name, a) in [
            ("delivery", &settled.delivery),
            ("place", &settled.place),
            ("proof", &settled.proof),
        ] {
            lines.push(format!(
                "  {name}: {} ({}): {}",
                a.said.as_str(),
                a.code,
                crate::cmd::shown(&a.reason)
            ));
            if let Some(next) = &a.next {
                lines.push(format!("    next: {}", crate::cmd::shown(next)));
            }
        }
        let now = now_secs();
        for (label, copy) in [("target", &self.target_copy), ("main", &self.main_copy)] {
            if let Some(held) = copy.as_ref().filter(|c| c.commit.is_some()) {
                let (age, basis) = held.age(now);
                lines.push(format!(
                    "  {label}: {} at {}, age {} ({})",
                    crate::cmd::shown(&held.name),
                    held.commit.as_deref().unwrap_or_default(),
                    age.map_or_else(|| "unknown".to_string(), |s| format!("{s}s")),
                    basis.unwrap_or("no reflog, no fetch")
                ));
            } else {
                lines.push(format!("  {label}: not held in this clone"));
            }
        }
        (lines, code)
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `work start` with `--no-fetch` or `--json`: judge, print, and return the
/// documented exit code.
pub(super) fn start(
    task_id: &str,
    target: Option<&str>,
    on: &[String],
    no_fetch: bool,
    json_out: bool,
) -> i32 {
    let judged = if no_fetch {
        judge_within(task_id, target, on, ANSWER_LIMIT)
    } else {
        judge(task_id, target, on, false)
    };
    if json_out {
        print_json(&judged)
    } else {
        let (lines, code) = judged.text();
        for line in &lines {
            println!("{line}");
        }
        code
    }
}

/// The longest the read-only answer may take. Agent Fleet stops CodeFlow
/// after 30 seconds; the document must come before that.
const ANSWER_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The read-only judgment, given at most `limit`. The files CodeFlow reads
/// itself are opened without following a link or blocking; a record,
/// policy or state file the shared readers open could still be a FIFO or a
/// device that blocks. Then the answer is an error document within
/// `limit`, and the exit ends the blocked read.
fn judge_within(
    task_id: &str,
    target: Option<&str>,
    on: &[String],
    limit: std::time::Duration,
) -> Judged {
    let (send, receive) = std::sync::mpsc::channel();
    let (task, wanted, pins) = (task_id.to_string(), target.map(str::to_string), on.to_vec());
    std::thread::spawn(move || {
        // The receiver is gone only after a timeout, when nobody waits.
        let _ = send.send(judge(&task, wanted.as_deref(), &pins, true));
    });
    match receive.recv_timeout(limit) {
        Ok(judged) => judged,
        Err(error) => {
            let judged = Judged {
                task_id: task_id.to_string(),
                no_fetch: true,
                fetched: Some(false),
                wrote: None,
                error: Some(format!(
                    "the answer was not ready within {} seconds ({error}); a file it reads may be a FIFO or a device that blocks",
                    limit.as_secs()
                )),
                ..Judged::default()
            };
            not_judged_all(judged, "the answer did not finish in time")
        }
    }
}

/// Print the one document and return its exit code.
fn print_json(judged: &Judged) -> i32 {
    let (doc, code) = judged.document();
    // JSON keeps each value exact; its bytes hold no hidden character
    // (`display_json`, TSK-388).
    println_block!(codeflow_core::git::TextBlock::json(&doc.to_string()));
    code
}

/// `work start --json` where the working directory cannot be resolved:
/// the error document, exit [`EXIT_ERROR`].
pub(super) fn folder_gone(task_id: &str, no_fetch: bool, error: &std::io::Error) -> i32 {
    let judged = Judged {
        task_id: task_id.to_string(),
        no_fetch,
        fetched: Some(false),
        wrote: Some(false),
        error: Some(format!("cannot resolve the current directory: {error}")),
        ..Judged::default()
    };
    print_json(&not_judged_all(
        judged,
        "the current directory cannot be read",
    ))
}

#[allow(clippy::too_many_lines)] // the questions in the order the plain form judges them
fn judge(task_id: &str, target: Option<&str>, on: &[String], no_fetch: bool) -> Judged {
    let mut j = Judged {
        task_id: task_id.to_string(),
        no_fetch,
        fetched: Some(false),
        wrote: Some(false),
        ..Judged::default()
    };
    if no_fetch {
        // No git process starts from here on, whichever check asks for one.
        codeflow_core::git::forbid_git_processes();
    }
    if no_fetch && !on.is_empty() {
        j.error = Some(
            "--on needs the network to verify each predecessor's review; leave it out with --no-fetch"
                .to_string(),
        );
        return not_judged_all(j, "the arguments were refused");
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            j.error = Some(format!("cannot resolve the current directory: {error}"));
            return not_judged_all(j, "the current directory cannot be read");
        }
    };
    j.folder = Some(cwd.clone());
    let repo = match codeflow_core::hooks::repo::open(&cwd) {
        Ok(Some(repo)) => repo,
        Ok(None) => {
            j.repository = Some(false);
            j.place.push(Answer::no(
                "no_repository",
                format!(
                    "{} is not inside a Git repository",
                    codeflow_core::git::display_path(&cwd)
                ),
                Some(format!(
                    "run `codeflow work start {task_id}` in the task's work folder"
                )),
            ));
            j.delivery
                .push(Answer::not_judged("there is no repository"));
            j.proof.push(Answer::not_judged("there is no repository"));
            return j;
        }
        Err(error) => {
            j.place.push(Answer::unknown(
                "repository_unreadable",
                format!("the repository cannot be read: {error}"),
                None,
            ));
            j.delivery
                .push(Answer::not_judged("the repository cannot be read"));
            j.proof
                .push(Answer::not_judged("the repository cannot be read"));
            return j;
        }
    };
    j.repository = Some(true);
    let Some(root) = repo.workdir().map(Path::to_path_buf) else {
        j.place.push(Answer::no(
            "no_work_folder",
            "the repository has no work folder",
            None,
        ));
        j.delivery
            .push(Answer::not_judged("there is no work folder"));
        j.proof.push(Answer::not_judged("there is no work folder"));
        return j;
    };
    j.folder = Some(root.clone());
    // The read-only form compares its git files before and after; a change
    // is a hidden write, and the answer stops as an error.
    let before = no_fetch.then(|| codeflow_core::workgraph::held_copy::git_files(&repo));

    // An undeterminable tracking state blocks whatever the level says, as
    // the plain form and CI's `work.tracking_state` do.
    if let Err(error) = durable_work_tracking_enabled(&root) {
        j.delivery.push(Answer::unknown(
            "tracking_unknown",
            work_start::tracking_state_message(error),
            Some("repair CodeFlow state or task-home access".to_string()),
        ));
    }
    match Policy::load_effective(&root) {
        Ok((policy, _)) => {
            j.planning_level = Some(match policy.git.work_planning_level() {
                PolicyLevel::Block => "block",
                PolicyLevel::Warn => "warn",
                PolicyLevel::Allow => "allow",
                PolicyLevel::Off => "off",
            });
        }
        Err(error) => j.delivery.push(Answer::unknown(
            "policy_unreadable",
            format!(
                "the policy cannot be read: {}",
                codeflow_core::git::display_message(&error)
            ),
            None,
        )),
    }

    if !no_fetch {
        match readiness::refresh_claim_counted(&root, task_id) {
            Ok(remotes) => {
                j.fetched = Some(remotes > 0);
                j.wrote = Some(remotes > 0);
            }
            Err(error) => {
                // A fetch may have run part of the way before the error.
                j.fetched = None;
                j.wrote = None;
                j.proof.push(Answer::unknown(
                    "fetch_failed",
                    format!("the fetch failed: {error}"),
                    None,
                ));
            }
        }
    }
    let pins = if no_fetch || on.is_empty() {
        Vec::new()
    } else {
        match super::resolve_pins(&root, on) {
            Ok(pins) => pins,
            Err(error) => {
                j.delivery.push(Answer::no("pin_unverified", error, None));
                Vec::new()
            }
        }
    };

    let branch_ok = judge_place(&mut j, &repo, &root, task_id);
    let target = judge_target(&mut j, &repo, &root, task_id, target);
    judge_delivery(&mut j, &root, task_id, target.as_deref(), branch_ok, &pins);
    if let Some(target) = target.as_deref() {
        judge_way_to_main(&mut j, &repo, &root, task_id, target);
    }
    j.task = Some(task_facts(&repo, &root, task_id, j.records_at.as_deref()));
    if let Some(branch) = j.branch.clone() {
        // The plain form judges which of these landed with `git cherry`;
        // the read-only form lists them unjudged, and so does `--json`.
        match readiness::other_branches_unjudged(&root, task_id, &branch) {
            Ok(others) => j.other_branches = others,
            Err(error) => j.other_branches_problem = Some(error),
        }
    }
    if no_fetch {
        let refused = codeflow_core::git::refused_git_processes();
        if refused > 0 {
            j.delivery.push(Answer::unknown(
                "needs_git_process",
                format!(
                    "{refused} check(s) here need a git process (such as git cherry or git rev-list), which the read-only form does not start; what only they can prove is not known"
                ),
                Some(format!("run `codeflow work start {task_id}` without --no-fetch")),
            ));
        }
    }
    if let Some(before) = before {
        check_hidden_writes(&mut j, &repo, before);
    }

    // The plain form records a reviewed claim base after a passing start;
    // the read-only form never writes.
    if !no_fetch {
        let settled = j.settled();
        let all_yes = [&settled.delivery, &settled.place, &settled.proof]
            .iter()
            .all(|a| a.said == Said::Yes);
        if let (true, Some(branch), Some(target)) = (all_yes, j.branch.clone(), target) {
            match codeflow_core::workgraph::claim_base::renew_reviewed(
                &root, task_id, &branch, &target, &pins,
            ) {
                Ok(Some(note)) => {
                    j.base_note = Some(note);
                    j.wrote = Some(true);
                }
                Ok(None) => {}
                Err(error) => {
                    if j.wrote != Some(true) {
                        j.wrote = None;
                    }
                    j.place.push(Answer::unknown(
                        "claim_base_not_recorded",
                        format!("recording the reviewed claim base failed: {error}"),
                        None,
                    ));
                }
            }
        }
    }
    j
}

/// The most changed paths one error names.
const NAMED_PATHS: usize = 5;

/// Compare the git files taken before the read-only answer with those
/// after it. A change is a hidden write: the command says so and stops as
/// an error, never yes. A comparison that cannot be made leaves `place`
/// unknown.
fn check_hidden_writes(
    j: &mut Judged,
    repo: &Repository,
    before: Result<codeflow_core::workgraph::held_copy::GitFiles, String>,
) {
    let refs: Vec<String> = [
        Some("HEAD".to_string()),
        j.branch
            .as_ref()
            .map(|branch| format!("refs/heads/{branch}")),
        j.target_copy.as_ref().map(|copy| copy.reference.clone()),
        j.main_copy.as_ref().map(|copy| copy.reference.clone()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let after = codeflow_core::workgraph::held_copy::git_files(repo);
    match (before, after) {
        (Ok(before), Ok(after)) => {
            let changed = before.changed(&after, &refs);
            if !changed.is_empty() {
                let named: Vec<_> = changed
                    .iter()
                    .take(NAMED_PATHS)
                    .map(|path| codeflow_core::git::display_path(path))
                    .collect();
                j.wrote = Some(true);
                j.error = Some(format!(
                    "the read-only answer changed git files it must leave alone, so it stops without an answer: {} ({} in all)",
                    named.join(", "),
                    changed.len()
                ));
            }
        }
        (Err(error), _) | (_, Err(error)) => j.place.push(Answer::unknown(
            "self_check_unreadable",
            format!("the git files cannot be compared before and after: {error}"),
            None,
        )),
    }
}

fn not_judged_all(mut j: Judged, why: &str) -> Judged {
    j.delivery.push(Answer::not_judged(why));
    j.place.push(Answer::not_judged(why));
    j.proof.push(Answer::not_judged(why));
    j
}

/// The folder and branch checks of `place`. Returns whether the branch
/// carries the task.
fn judge_place(j: &mut Judged, repo: &Repository, root: &Path, task_id: &str) -> bool {
    let main_folder = !repo.is_worktree();
    j.main_folder = Some(main_folder);
    if main_folder {
        j.place.push(Answer::no(
            "main_folder",
            "this is the main folder of the repository; work on a task runs in a linked worktree of its branch",
            Some(format!(
                "git worktree add .worktrees/<folder> <branch of {task_id}>, then run this command there"
            )),
        ));
    }
    let claim_step = Some(format!(
        "check out the branch of {task_id}, or claim it with `codeflow work claim {task_id}`"
    ));
    let branch_ok = match repo.head() {
        // OS text rule (issue 79): the branch is read as bytes and matched
        // only as valid text; a name that is not is refused, shown escaped.
        Ok(head) if head.is_branch() => match codeflow_core::git::name::reference_shorthand(&head)
            .rule_text()
            .map(str::to_string)
        {
            Ok(branch) => {
                let branch = branch.as_str();
                j.branch = Some(branch.to_string());
                match work_start::task_id_from_branch(root, branch) {
                    Ok(Some(id)) if id == task_id => true,
                    Ok(_) => {
                        j.place.push(Answer::no(
                            "wrong_branch",
                            format!(
                                "branch '{branch}' does not carry {task_id} on a work prefix (<prefix>/{task_id}-<slug>)"
                            ),
                            claim_step,
                        ));
                        false
                    }
                    Err(error) => {
                        j.place.push(Answer::unknown(
                            "branch_unreadable",
                            format!("the branch cannot be judged: {error}"),
                            None,
                        ));
                        false
                    }
                }
            }
            Err(error) => {
                j.place.push(Answer::no(
                    "wrong_branch",
                    format!("the branch name is not valid UTF-8 ({})", error.display()),
                    claim_step,
                ));
                false
            }
        },
        Ok(_) => {
            j.place.push(Answer::no(
                "no_branch",
                "HEAD is detached, so no branch carries the task",
                claim_step,
            ));
            false
        }
        Err(error) => {
            j.place.push(Answer::no(
                "no_branch",
                format!("HEAD names no commit: {}", error.message()),
                claim_step,
            ));
            false
        }
    };
    let mut options = git2::StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(false)
        .include_ignored(false)
        .exclude_submodules(true);
    let files = match repo.statuses(Some(&mut options)) {
        Ok(statuses) => Some(
            statuses
                .iter()
                .filter(|entry| entry.status() != git2::Status::CURRENT)
                .count(),
        ),
        Err(error) => {
            j.place.push(Answer::unknown(
                "status_unreadable",
                format!(
                    "the state of the work folder cannot be read: {}",
                    error.message()
                ),
                None,
            ));
            None
        }
    };
    // Submodules are judged on their own, whatever their `ignore` setting
    // says: a submodule with new commits, changed or untracked files is a
    // change. One that cannot be read leaves the folder unknown, never clean.
    let submodules = match submodule_changes(repo) {
        Ok(count) => Some(count),
        Err(error) => {
            j.place.push(Answer::unknown(
                "submodules_unreadable",
                format!("the submodules of the work folder cannot be read: {error}"),
                None,
            ));
            None
        }
    };
    j.changes = files
        .zip(submodules)
        .map(|(files, submodules)| files + submodules);
    let files = files.unwrap_or(0);
    let submodules = submodules.unwrap_or(0);
    if files + submodules > 0 {
        j.place.push(Answer::no(
            "folder_dirty",
            format!(
                "the work folder has {files} uncommitted change(s) and {submodules} changed submodule(s)"
            ),
            Some("commit or remove the changes, then run this command again".to_string()),
        ));
    }
    branch_ok
}

/// How many submodules have new commits, staged or changed files, or
/// untracked files, read in process with every `ignore` setting overridden.
/// A submodule that is not checked out has no change.
fn submodule_changes(repo: &Repository) -> Result<usize, String> {
    use git2::SubmoduleStatus as S;
    let changed = S::INDEX_ADDED
        | S::INDEX_DELETED
        | S::INDEX_MODIFIED
        | S::WD_ADDED
        | S::WD_DELETED
        | S::WD_MODIFIED
        | S::WD_INDEX_MODIFIED
        | S::WD_WD_MODIFIED
        | S::WD_UNTRACKED;
    let submodules = repo
        .submodules()
        .map_err(|error| error.message().to_string())?;
    let mut count = 0;
    for submodule in &submodules {
        let name = match std::str::from_utf8(submodule.name_bytes()) {
            Ok(name) => name,
            Err(error) => return Err(format!("a submodule name is not valid UTF-8: {error}")),
        };
        let status = repo
            .submodule_status(name, git2::SubmoduleIgnore::None)
            .map_err(|error| format!("submodule '{name}': {}", error.message()))?;
        if status.intersects(changed) {
            count += 1;
        }
    }
    Ok(count)
}

/// The target line and the copies of it and of `main` this clone holds.
fn judge_target(
    j: &mut Judged,
    repo: &Repository,
    root: &Path,
    task_id: &str,
    requested: Option<&str>,
) -> Option<String> {
    match work_start::default_work_target(root) {
        Ok(Some(main)) => j.main_copy = read_copy(j, repo, &main),
        Ok(None) => {}
        Err(error) => j.proof.push(Answer::unknown(
            "main_unknown",
            format!("the copy of main cannot be read: {error}"),
            None,
        )),
    }
    let declared = match requested {
        Some(target) => Some(target.to_string()),
        None => match declared_work_target(root, task_id) {
            Ok(declared) => declared,
            Err(error) => {
                j.delivery.push(Answer::no(
                    "records_invalid",
                    format!("the target of {task_id} cannot be read: {error}"),
                    Some("codeflow validate --docs".to_string()),
                ));
                None
            }
        },
    };
    let target = match resolve_work_target_checked(root, declared.as_deref()) {
        Ok(resolved) => resolved.map_or_else(|| "main".to_string(), |r| r.target),
        Err(error) => {
            let (code, said) = match &error {
                WorkStartError::DivergedTarget { .. } => ("target_diverged", Said::No),
                WorkStartError::Target(_) | WorkStartError::UnstableTarget(_) => {
                    ("no_target", Said::No)
                }
                _ => ("target_unknown", Said::Unknown),
            };
            let answer = Answer {
                said,
                code,
                reason: error.to_string(),
                next: None,
            };
            j.proof.push(answer);
            return None;
        }
    };
    let copy = read_copy(j, repo, &target);
    if copy.as_ref().is_some_and(|c| c.commit.is_none()) {
        j.proof.push(Answer::unknown(
            "target_missing",
            format!("this clone holds no copy of '{target}'"),
            Some(format!(
                "git fetch, then run `codeflow work start {task_id} --no-fetch` again"
            )),
        ));
    }
    j.target_copy = copy;
    j.target = Some(target.clone());
    Some(target)
}

/// The `delivery` question: the readiness core, at the merge base of HEAD
/// and the target, as the plain form judges it.
fn judge_delivery(
    j: &mut Judged,
    root: &Path,
    task_id: &str,
    target: Option<&str>,
    branch_ok: bool,
    pins: &[ReviewedPin],
) {
    let workgraph = validate_workgraph(root);
    if !workgraph.is_clean() {
        let quoted: Vec<_> = workgraph
            .issues
            .iter()
            .take(QUOTED_FINDINGS)
            .cloned()
            .collect();
        let more = workgraph.issues.len().saturating_sub(QUOTED_FINDINGS);
        j.delivery.push(Answer::no(
            "records_invalid",
            format!(
                "the workgraph is invalid: {}{}",
                quoted.join("; "),
                if more > 0 {
                    format!("; and {more} more")
                } else {
                    String::new()
                }
            ),
            Some("codeflow validate --docs".to_string()),
        ));
        return;
    }
    let Some(target) = target else {
        j.delivery
            .push(Answer::not_judged("the target line is not known"));
        return;
    };
    if branch_ok {
        match work_start::check_work_start_on(root, task_id, target, pins) {
            Ok(report) => {
                j.records_at = Some(report.merge_base);
                j.base_note = report.base_note;
                j.epic = report.epic_id;
                return;
            }
            Err(error) => {
                let (question, answer) = classify(&error, target, task_id);
                let delivery = question == Asked::Delivery;
                push(j, question, answer);
                if delivery {
                    return;
                }
            }
        }
    }
    // The branch or its claim base failed first: judge the records alone,
    // whatever the branch is called.
    match work_start::check_work_start_anchored(root, task_id, target) {
        Ok(report) => {
            j.records_at = Some(report.merge_base);
            j.epic = report.epic_id;
        }
        Err(error) => {
            let (question, answer) = classify(&error, target, task_id);
            if question == Asked::Delivery {
                j.delivery.push(answer);
            } else {
                push(j, question, answer);
                j.delivery.push(Answer::not_judged(
                    "an earlier check of place or proof failed",
                ));
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Delivery,
    Place,
    Proof,
}

/// Add `answer` to its question once: the folder check may already have
/// named the same cause, such as a wrong branch.
fn push(j: &mut Judged, question: Asked, answer: Answer) {
    let question = match question {
        Asked::Delivery => &mut j.delivery,
        Asked::Place => &mut j.place,
        Asked::Proof => &mut j.proof,
    };
    if !question.found.iter().any(|seen| seen.code == answer.code) {
        question.push(answer);
    }
}

/// Which question a refusal of the readiness core answers, and how.
fn classify(error: &WorkStartError, target: &str, task_id: &str) -> (Asked, Answer) {
    let reason = error.to_string();
    let next = error.record_remedy(target, task_id).map(|r| r.to_string());
    match error {
        WorkStartError::Branch { .. } => (
            Asked::Place,
            Answer::no(
                "wrong_branch",
                reason,
                Some(format!(
                    "check out the branch of {task_id}, or claim it with `codeflow work claim {task_id}`"
                )),
            ),
        ),
        WorkStartError::MergeBase(_) => (Asked::Place, Answer::no("no_merge_base", reason, None)),
        WorkStartError::Base(_) => (Asked::Place, Answer::no("claim_base", reason, None)),
        WorkStartError::Repository(_) => (
            Asked::Place,
            Answer::unknown("repository_unreadable", reason, None),
        ),
        WorkStartError::Target(_) | WorkStartError::UnstableTarget(_) => {
            (Asked::Proof, Answer::no("no_target", reason, None))
        }
        WorkStartError::DivergedTarget { .. } => {
            (Asked::Proof, Answer::no("target_diverged", reason, None))
        }
        WorkStartError::MissingIntegrationTarget(_) | WorkStartError::TargetMismatch { .. } => {
            (Asked::Proof, Answer::no("target_mismatch", reason, None))
        }
        WorkStartError::DependencyLineUnknown { .. } => (
            Asked::Delivery,
            Answer::unknown("predecessor_unknown", reason, next),
        ),
        WorkStartError::TaskNotAnchored(_) => {
            (Asked::Delivery, Answer::no("task_missing", reason, next))
        }
        WorkStartError::InvalidGraph(_)
        | WorkStartError::MissingEpic { .. }
        | WorkStartError::MissingStandaloneReason(_)
        | WorkStartError::MissingDependency { .. }
        | WorkStartError::MissingSpec { .. } => (
            Asked::Delivery,
            Answer::no(
                "records_invalid",
                reason,
                next.or_else(|| Some("codeflow validate --docs".to_string())),
            ),
        ),
        WorkStartError::SpecNotReady { .. } => {
            (Asked::Delivery, Answer::no("spec_not_ready", reason, next))
        }
        _ => {
            let code = match error.not_ready() {
                NotReady::Closed => "task_closed",
                NotReady::Blocked => "task_blocked",
                NotReady::Waiting => "predecessors_open",
                NotReady::Invalid => "task_not_startable",
            };
            (Asked::Delivery, Answer::no(code, reason, next))
        }
    }
}

/// The way the target reaches `main` and the role that merges into the
/// target: `main` itself is merged by the operator through a pull request
/// (ADR-0006); an epic line bound by the records on `main` is landed by the
/// lead and reaches `main` through its epic's pull request.
fn judge_way_to_main(j: &mut Judged, repo: &Repository, root: &Path, task_id: &str, target: &str) {
    let Some(main) = j.main_copy.as_ref().filter(|c| c.commit.is_some()) else {
        j.proof.push(Answer::unknown(
            "main_unknown",
            "this clone holds no copy of main (origin/main, origin/master, main or master)",
            Some(format!(
                "git fetch, then run `codeflow work start {task_id} --no-fetch` again"
            )),
        ));
        return;
    };
    let main_name = logical(&main.name).to_string();
    let main_commit = main.commit.clone().unwrap_or_default();
    if logical(target) == main_name {
        j.way_to_main = Some("pull_request");
        j.merge_role = Some("operator");
        return;
    }
    let refused = |why: String| {
        Answer::no(
            "no_way_to_main",
            format!("'{target}' has no way to {main_name}: {why}"),
            Some(format!(
                "set integration_target of {task_id} to {main_name} or to its epic's line, in a planning change on {main_name}"
            )),
        )
    };
    if !logical(target).starts_with("integration/") {
        j.proof.push(refused(
            "it is neither main nor an epic line (integration/EPC-NNN-<slug>)".to_string(),
        ));
        return;
    }
    let head = match repo.head().and_then(|h| h.peel_to_commit()) {
        Ok(commit) => commit.id().to_string(),
        Err(error) => {
            j.proof.push(Answer::unknown(
                "head_unreadable",
                format!("HEAD cannot be read: {}", error.message()),
                None,
            ));
            return;
        }
    };
    match work_start::task_line_binding(
        root,
        task_id,
        &head,
        target,
        &[(main_commit.as_str(), main_name.as_str())],
    ) {
        Ok(EpicLineBinding::Bound) => {
            j.way_to_main = Some("epic_line");
            j.merge_role = Some("lead");
        }
        Ok(EpicLineBinding::Refused(why) | EpicLineBinding::Unbound(why)) => {
            j.proof.push(refused(why));
        }
        Err(error) => j.proof.push(Answer::unknown(
            "line_unknown",
            format!("the binding of '{target}' cannot be read: {error}"),
            None,
        )),
    }
}

/// The branch name without `refs/heads/`, `refs/remotes/<remote>/` or
/// `origin/`, as the readiness core compares targets.
fn logical(target: &str) -> &str {
    target
        .strip_prefix("refs/heads/")
        .or_else(|| {
            target
                .strip_prefix("refs/remotes/")
                .and_then(|value| value.split_once('/').map(|(_, branch)| branch))
        })
        .or_else(|| target.strip_prefix("origin/"))
        .unwrap_or(target)
}

/// The task as the records at `records_at` hold it (the merge base of HEAD
/// and the target), else as the checkout holds it.
fn task_facts(repo: &Repository, root: &Path, task_id: &str, records_at: Option<&str>) -> Value {
    let (graph, place) = match records_at {
        Some(revision) => (Graph::from_revision(repo, revision), revision.to_string()),
        None => (Graph::from_worktree(root), "checkout".to_string()),
    };
    let graph = match graph {
        Ok(graph) => graph,
        Err(error) => {
            return json!({
                "id": task_id,
                "found": null,
                "read_at": place,
                "problem": format!("the records cannot be read: {error}"),
            });
        }
    };
    let Some(record) = graph.records.get(task_id) else {
        return json!({"id": task_id, "found": false, "read_at": place});
    };
    let dependencies = codeflow_core::validate::parse_frontmatter_map(record.content.as_bytes())
        .map_err(|error| error.to_string())
        .and_then(|data| {
            codeflow_core::workgraph::deps::parse_dependencies(data.get("depends_on"))
        });
    let (predecessors, problem) = match dependencies {
        Ok(dependencies) => (
            Some(
                dependencies
                    .iter()
                    .map(|dep| {
                        let status = graph.records.get(&dep.id).map(|r| r.status.clone());
                        json!({
                            "id": dep.id,
                            "kind": dep.kind.as_str(),
                            "status": status,
                            "complete": status.as_deref() == Some("complete"),
                        })
                    })
                    .collect::<Vec<_>>(),
            ),
            None,
        ),
        Err(error) => (None, Some(format!("depends_on cannot be read: {error}"))),
    };
    json!({
        "id": task_id,
        "found": true,
        "read_at": place,
        "status": record.status,
        "epic": record.epic_id,
        "integration_target": record.integration_target,
        "criteria": record.criteria.items.len(),
        "predecessors": predecessors,
        "problem": problem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_no_outranks_an_unknown_and_a_yes() {
        let mut q = Question::default();
        q.push(Answer::unknown("u", "unknown first", None));
        q.push(Answer::no("n", "no second", None));
        assert_eq!(q.settle(Answer::yes("y", "fine")).code, "n");
        let empty = Question::default();
        assert_eq!(empty.settle(Answer::yes("y", "fine")).said, Said::Yes);
    }

    #[test]
    fn exit_codes_follow_the_answers() {
        let mut j = Judged::default();
        let s = j.settled();
        assert_eq!(j.verdict(&s), ("ready", EXIT_READY));
        j.proof.push(Answer::unknown("u", "x", None));
        let s = j.settled();
        assert_eq!(j.verdict(&s), ("unknown", EXIT_UNKNOWN));
        j.place.push(Answer::no("n", "x", None));
        let s = j.settled();
        assert_eq!(j.verdict(&s), ("refused", EXIT_REFUSED));
        j.error = Some("bad".into());
        let s = j.settled();
        assert_eq!(j.verdict(&s), ("error", EXIT_ERROR));
    }

    #[test]
    fn logical_names_drop_their_ref_prefixes() {
        assert_eq!(logical("refs/remotes/origin/main"), "main");
        assert_eq!(logical("origin/main"), "main");
        assert_eq!(
            logical("refs/heads/integration/EPC-1-x"),
            "integration/EPC-1-x"
        );
        assert_eq!(logical("main"), "main");
    }
}
