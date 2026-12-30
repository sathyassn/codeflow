//! `codeflow ci` — the CI-portable, binary-sourced verification of a commit
//! range and branch name against `.codeflow/policy.json` (charter §6.4, §6.1
//! plane 4). This is the SINGLE SOURCE OF TRUTH the CI plane calls: it reuses
//! the very same `standards`/`policy` check functions the git-client hooks and
//! the Claude git-guard use, so the CI checks can never drift from the hooks
//! (ADR-0017). Per-platform CI files (GitHub/GitLab/Bitbucket/generic) are thin
//! wrappers that install codeflow and shell out to this command.
//!
//! Exit 1 when any block-level violation is found; 0 when clean or only
//! warnings (which are printed, then the gate proceeds). Exit 2 when the
//! verification could not run in full: range or acceptance context could not
//! be resolved, the commit checks were skipped (no
//! base ref resolved, or the range could not be enumerated) or an explicit
//! `--pr-body-file` was unreadable: an unverified range is not a pass. The
//! scaffolded wrappers avoid the skip state entirely (full-depth checkout
//! plus explicit `--base`/`--head`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

mod acceptance;
mod adopter;
mod authority_line;
mod change_class;
mod changelog;
mod classification;
mod conflict_markers;
mod context;
pub(super) use context::{judged_declared_target, Declared};
mod id_registry;
mod judging;
mod line_tip;
pub(crate) mod pr_body;
mod work_records;
mod workflow_change;

use change_class::ChangeClass;
use clap::Args;
use codeflow_core::hooks::policy::{Policy, PolicySource};
use codeflow_core::hooks::{
    adoption, any_blocking, git_hook, policy_schema, standards, GitPolicy, PolicyLevel, Violation,
};
use codeflow_core::scaffold::ScaffoldManifest;
use codeflow_core::validate::validate_workgraph;
use codeflow_core::workgraph::acceptance::{ReceivingTip, ReceivingTipSource};
use codeflow_core::workgraph::work_start::ReviewedPin;
use codeflow_core::workgraph::{
    branch_claims_task_id, declared_work_target, declared_work_target_at_revision,
    durable_work_tracking_enabled, resolve_work_target_checked, task_id_from_branch,
    task_id_from_branch_at,
};
use judging::{judging_policy, Authority};
use pr_body::find_section;

use crate::embedded::EmbeddedAssets;

#[derive(Debug, Args)]
pub struct CiArgs {
    /// Base ref of the range (exclusive). When omitted: CI base metadata,
    /// `CODEFLOW_DEFAULT_BRANCH`, then --into or the branch's declared target, then policy
    /// protected branches. Each is read by exact ref: a `refs/` name as written, `origin/<name>`
    /// as `refs/remotes/origin/<name>`, another name as `refs/remotes/origin/<name>` then
    /// `refs/heads/<name>`, except that a declared target reads only its remote-tracking ref.
    /// A given --base is the revision it names. An unresolved or unsuitable declared target
    /// warns; pass --base to select the intended range.
    #[arg(long, value_name = "REF")]
    pub base: Option<String>,

    /// Head ref of the range (inclusive). Auto-detected from CI env when omitted.
    #[arg(long, value_name = "REF")]
    pub head: Option<String>,

    /// Branch context for naming policy and acceptance binding (frozen or amendable).
    /// Defaults to CI metadata, then the checkout. Without --into, its declared target selects
    /// the base when no --base or CI base exists: a task's `integration_target`,
    /// a plan/EPC-NNN branch's epic line (or the default branch for a records-only planning
    /// branch whose changed own-epic tasks declare the default branch, or declare no target
    /// while its default merge-base is ahead of every competing epic line), or the default
    /// branch for integration/*.
    /// A planning branch refuses and requires --into and --base when changed own-epic tasks
    /// declare conflicting targets, declare a non-default target that does not match the sole
    /// epic line, or declare the default branch while including commits from a diverged epic
    /// line outside it.
    /// Only protected branches and bound epic lines may supply a declared target: records on a
    /// protected branch or at the line's `origin/<line>` ref must bind the line to its epic,
    /// and the branch's task must belong to that epic or be a standalone task that declares the line.
    /// Declared bases use only `origin/<name>`;
    /// local branches, including protected names,
    /// never supply them. Missing remote refs warn and keep the protected fallback.
    /// Pre-push uses a second protected name only when its advertised tip equals the
    /// destination default's tip.
    /// Host protection cannot be verified offline: protect integration/* and every name in
    /// `protected_branches` on the host. A bare run reads the local remote-tracking ref;
    /// git-guard refuses update-ref of refs/remotes/*.
    /// Pass --branch when an explicit --head belongs to another line.
    #[arg(long, value_name = "NAME")]
    pub branch: Option<String>,

    /// PR/MR body text to scan for AI attribution, emoji, policy characters
    /// (ADR-0067), and the required section structure.
    #[arg(long, value_name = "TEXT")]
    pub pr_body: Option<String>,

    /// Read the PR/MR body from a file (scanned like `--pr-body`).
    #[arg(long, value_name = "FILE")]
    pub pr_body_file: Option<PathBuf>,

    /// The actor or app id that opened or updated the pull request, as the
    /// CI workflow passes it for trusted automation profiles (SPC-013 R-82).
    /// It is trusted only in a GitHub Actions pull request event from the
    /// same repository whose actor it names; a local run, another CI or a
    /// fork is `unknown` whatever is given.
    #[arg(long, value_name = "ACTOR", default_value = "unknown")]
    pub actor: String,

    /// The commit whose `work_records_baseline` governs the work-record
    /// check (default: the base). The pre-push hook passes the destination
    /// branch's current tip, since its base bounds every destination tip.
    #[arg(long, value_name = "REF", hide = true)]
    pub baseline_from: Option<String>,

    /// The commit whose `.codeflow/policy.json` judges the range (default:
    /// the base). The pre-push hook passes its candidate authority, the
    /// destination default branch's tip, since a range's base can be an
    /// old fork point or the branch's own last push.
    #[arg(long, value_name = "REF", hide = true)]
    pub policy_from: Option<String>,

    /// The base of the commit checks alone (default: the base): they run
    /// over `<REF>..head`, while every other check keeps the base. The
    /// pre-push hook passes its candidate authority's tip, so history the
    /// destination already holds under another name, or that an earlier
    /// push carried, is still checked, as the hosted job's range from the
    /// target tip checks it.
    #[arg(long, value_name = "REF", hide = true)]
    pub commits_from: Option<String>,

    /// The level of the rule of a plane that runs this check (pre-push
    /// passes `git.test_gate_on_push`): each finding prints at the lower of
    /// its own level and this one where its rule permits a downgrade
    /// (SPC-013 R-80).
    #[arg(long, value_name = "LEVEL", hide = true, value_parser = parse_level)]
    pub run_level: Option<PolicyLevel>,

    /// Write the rule id of each blocking finding, one per line, to this
    /// existing file: the pre-push hook names them in its refusal record
    /// (TSK-149) without reading them back from the printed findings.
    #[arg(long, value_name = "FILE", hide = true)]
    pub blocking_rules_out: Option<PathBuf>,

    /// Read PR bodies for `scripts/release.py`, the one reader both use:
    /// a JSON array of body strings on stdin, and on stdout
    /// `{"protocol": READ_PROTOCOL, "readings": [...]}`, each reading the
    /// Release impact fields (`null` without exactly one section), the
    /// Breaking change sections' visible text, and this check's Release
    /// impact findings under the default policy. Reads no repository and no
    /// range.
    #[arg(long, hide = true, exclusive = true)]
    pub read_release_impact: bool,

    /// The branch a pull request merges into (default: the CI-provided
    /// target branch, the branch's declared target, a named --base, a unique protected
    /// or eligible epic line at the base commit, then the repository default).
    /// An ambiguous commit-ID base requires --into or --branch. A range whose head
    /// or target matches the release pattern is judged as a
    /// release range (SPC-013 R-120). Deciding that asks the destination for
    /// its default branch and that branch's policy, so on a private
    /// repository the job running codeflow ci needs read access to it. On
    /// GitHub Actions, pass the run's token to the codeflow ci step only
    /// (`CODEFLOW_CI_TOKEN: ${{ github.token }}`, with `permissions:
    /// contents: read`); it is sent only to this run's repository over
    /// HTTPS, and the checkout keeps `persist-credentials: false`.
    #[arg(long, value_name = "BRANCH")]
    pub into: Option<String>,

    /// Where the judged branch lives: the URL or path whose default target
    /// supplies the release pattern (default: `origin`'s URL). The pre-push
    /// hook passes the location pushed to.
    #[arg(long, value_name = "URL", hide = true)]
    pub destination: Option<String>,

    /// Read the destination's advertisement (`git ls-remote --symref` of
    /// its HEAD, branches and tags) from stdin instead of asking it again.
    /// The pre-push hook passes what it already asked. It is the hook's
    /// hand-off, not an authority: a run given it is advisory only, and
    /// hosted CI never passes it.
    #[arg(long, hide = true, requires = "destination")]
    pub advertisement_stdin: bool,

    /// Judge the head as the next tip of this integration line, as a
    /// landing candidate is: every commit on the head's first-parent chain
    /// from the line's fetched tip (`origin/<LINE>`) must be a merge or a
    /// direct commit a landed `line_adoptions` entry names, the rule the
    /// pre-push hook applies to a push to the line (`work.epic_line`).
    /// Without it, a run with no pull request and no push context whose
    /// base is the fetched tip of exactly one epic line cannot tell how the
    /// head reaches the line and refuses when the head would add a direct
    /// commit; pass `--into <LINE>` or the body for a pull request head
    /// that lands by merge.
    #[arg(long, value_name = "LINE", conflicts_with_all = ["into", "pushed_ref"])]
    pub line_tip: Option<String>,

    /// The ref a push updates. The pre-push hook passes it: a push is not
    /// a landing candidate, and the hook itself judges a push to a line.
    #[arg(long, value_name = "REF", hide = true)]
    pub pushed_ref: Option<String>,

    /// Maximum wall-clock seconds any single verification step may run before
    /// failing closed. Overrides `CODEFLOW_CI_STEP_TIMEOUT_SECONDS`. Must be
    /// a whole number of seconds, at least 1. Default 300.
    #[arg(long, value_name = "SECONDS")]
    pub step_timeout_seconds: Option<u64>,
}

/// Environment variable setting the per-step wall-clock timeout in seconds
/// when `--step-timeout-seconds` is omitted. Must be a whole number >= 1.
const STEP_TIMEOUT_ENV: &str = "CODEFLOW_CI_STEP_TIMEOUT_SECONDS";

/// Default per-step wall-clock timeout in seconds (5 minutes).
const DEFAULT_STEP_TIMEOUT_SECONDS: u64 = 300;

/// Always-blocking rule id reported when a verification step exceeds its
/// wall-clock deadline.
const STEP_TIMEOUT_RULE: &str = "git.ci_step_timeout";

/// Remediation printed when a verification step exceeds its wall-clock limit.
const STEP_TIMEOUT_REMEDY: &str = "re-run with a higher --step-timeout-seconds or CODEFLOW_CI_STEP_TIMEOUT_SECONDS, narrow the judged range with --base, or inspect large merges in the range";

/// Grace buffer added to the process-level watchdog for steps that enforce
/// the deadline cooperatively, so the cooperative timeout reports exact
/// commit counts first while a blocked call still cannot hang.
const COOPERATIVE_WATCHDOG_GRACE: Duration = Duration::from_secs(2);

fn format_elapsed(elapsed: Duration) -> String {
    format!("{:.2}s", elapsed.as_secs_f64())
}

fn emit_progress(line: &str) {
    use std::io::Write as _;
    let mut err = std::io::stderr().lock();
    let _ = term_writeln!(err, "{line}");
    let _ = err.flush();
}

fn flush_stdout() {
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
}

fn resolve_step_timeout_env(environment: &BTreeMap<String, String>) -> Result<Duration, String> {
    if let Some(raw) = environment.get(STEP_TIMEOUT_ENV) {
        let parsed = raw.parse::<u64>().ok().filter(|secs| *secs >= 1);
        return parsed.map(Duration::from_secs).ok_or_else(|| {
            format!(
                "{STEP_TIMEOUT_ENV} must be a whole number of seconds, at least 1 (got '{}')",
                codeflow_core::git::display_text(raw)
            )
        });
    }
    Ok(Duration::from_secs(DEFAULT_STEP_TIMEOUT_SECONDS))
}

fn resolve_step_timeout(
    args: &CiArgs,
    environment: &BTreeMap<String, String>,
) -> Result<Duration, String> {
    if let Some(secs) = args.step_timeout_seconds {
        if secs == 0 {
            return Err(
                "--step-timeout-seconds must be a whole number of seconds, at least 1 (got 0)"
                    .to_string(),
            );
        }
        return Ok(Duration::from_secs(secs));
    }
    resolve_step_timeout_env(environment)
}

/// The range the run compares, set once when the commit range is read, so a
/// step that runs out of time names its base and its size.
static COMPARED_RANGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// `"; it was comparing base B with head H, N commit(s)"` once the range is
/// known, else nothing.
fn compared_range() -> String {
    COMPARED_RANGE
        .get()
        .map_or_else(String::new, |range| format!("; it was comparing {range}"))
}

fn step_timeout_violation(
    rule: &str,
    step: &str,
    commits: Option<(usize, usize)>,
    elapsed: Duration,
    limit: Duration,
) -> Violation {
    let progress = match commits {
        Some((processed, total)) => format!("; {processed}/{total} commits processed"),
        None => String::new(),
    };
    Violation::always_blocking(
        rule,
        format!(
            "step {step} timed out after {} (limit {}{progress}{})",
            format_elapsed(elapsed),
            format_elapsed(limit),
            compared_range()
        ),
        STEP_TIMEOUT_REMEDY,
    )
}

/// Emits flushed stderr progress on step start and completion, enforces the
/// per-step deadline, and optionally arms a process-level watchdog so no step
/// can hang silently.
struct StepGuard {
    name: &'static str,
    started: Instant,
    limit: Duration,
    signal: Option<Arc<(Mutex<bool>, Condvar)>>,
    watchdog: Option<std::thread::JoinHandle<()>>,
    emit_lifecycle: bool,
    finished: bool,
}

impl StepGuard {
    fn start(
        name: &'static str,
        limit: Duration,
        arm_watchdog: bool,
        watchdog_grace: Duration,
        blocking_rules_out: Option<&Path>,
    ) -> Self {
        Self::start_with_mode(
            name,
            limit,
            arm_watchdog,
            watchdog_grace,
            blocking_rules_out,
            true,
        )
    }

    fn start_quiet(
        name: &'static str,
        limit: Duration,
        arm_watchdog: bool,
        watchdog_grace: Duration,
        blocking_rules_out: Option<&Path>,
    ) -> Self {
        Self::start_with_mode(
            name,
            limit,
            arm_watchdog,
            watchdog_grace,
            blocking_rules_out,
            false,
        )
    }

    fn start_with_mode(
        name: &'static str,
        limit: Duration,
        arm_watchdog: bool,
        watchdog_grace: Duration,
        blocking_rules_out: Option<&Path>,
        emit_lifecycle: bool,
    ) -> Self {
        if emit_lifecycle {
            emit_progress(&format!("codeflow ci: step {name}: starting"));
        }
        let started = Instant::now();
        let (signal, watchdog) = if arm_watchdog {
            let pair = Arc::new((Mutex::new(false), Condvar::new()));
            let thread_pair = Arc::clone(&pair);
            let wait_for = limit.saturating_add(watchdog_grace);
            let out_path = blocking_rules_out.map(Path::to_path_buf);
            let handle = std::thread::spawn(move || {
                let (lock, cvar) = &*thread_pair;
                let mut done = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let mut remaining = wait_for;
                while !*done {
                    let before = Instant::now();
                    let (guard, timeout) = cvar
                        .wait_timeout(done, remaining)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    done = guard;
                    if *done {
                        return;
                    }
                    let waited = before.elapsed();
                    if timeout.timed_out() || waited >= remaining {
                        let elapsed = started.elapsed();
                        let violation =
                            step_timeout_violation(STEP_TIMEOUT_RULE, name, None, elapsed, limit);
                        emit_progress(&format!(
                            "codeflow ci: step {name}: timed out after {} (limit {}{})",
                            format_elapsed(elapsed),
                            format_elapsed(limit),
                            compared_range()
                        ));
                        emit_progress(&violation.render("ci"));
                        let mut failed_line = codeflow_core::terminal::Line::new();
                        failed_line.text("codeflow ci: ");
                        failed_line.token(
                            &codeflow_core::terminal::Sign::Failed
                                .token(codeflow_core::terminal::stderr_style()),
                        );
                        failed_line.text(": 1 blocking, 0 warning(s)");
                        {
                            use std::io::Write as _;
                            let mut err = std::io::stderr().lock();
                            let _ = term_writeln_line!(err, failed_line);
                            let _ = err.flush();
                        }
                        if let Some(out) = out_path.as_deref() {
                            write_blocking_rules(
                                out,
                                &[TaggedViolation {
                                    sha: None,
                                    violation,
                                }],
                            );
                        }
                        std::process::exit(1);
                    }
                    remaining = remaining.saturating_sub(waited);
                }
            });
            (Some(pair), Some(handle))
        } else {
            (None, None)
        };
        Self {
            name,
            started,
            limit,
            signal,
            watchdog,
            emit_lifecycle,
            finished: false,
        }
    }

    fn disarm(&mut self) {
        if let Some(pair) = self.signal.take() {
            let (lock, cvar) = &*pair;
            let mut done = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *done = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }

    fn finish(mut self, detail: Option<&str>) -> Result<(), Violation> {
        self.disarm();
        self.finished = true;
        let elapsed = self.started.elapsed();
        if elapsed >= self.limit {
            emit_progress(&format!(
                "codeflow ci: step {}: timed out after {} (limit {}{})",
                self.name,
                format_elapsed(elapsed),
                format_elapsed(self.limit),
                compared_range()
            ));
            return Err(step_timeout_violation(
                STEP_TIMEOUT_RULE,
                self.name,
                None,
                elapsed,
                self.limit,
            ));
        }
        if self.emit_lifecycle {
            let suffix = detail.map_or_else(String::new, |text| format!(" ({text})"));
            emit_progress(&format!(
                "codeflow ci: step {}: completed in {}{suffix}",
                self.name,
                format_elapsed(elapsed)
            ));
        }
        Ok(())
    }

    fn finish_timed_out(mut self, elapsed: Duration) {
        self.disarm();
        self.finished = true;
        emit_progress(&format!(
            "codeflow ci: step {}: timed out after {} (limit {}{})",
            self.name,
            format_elapsed(elapsed),
            format_elapsed(self.limit),
            compared_range()
        ));
    }
}

impl Drop for StepGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.disarm();
        }
    }
}

/// Environment variable holding the PR/MR body, consulted when neither
/// `--pr-body` nor `--pr-body-file` is given. The GitHub policy workflow does
/// not use it: the runner prints a step's environment, so that workflow writes
/// the body to a file and passes `--pr-body-file` (TSK-1040).
const PR_BODY_ENV: &str = "CODEFLOW_PR_BODY";

/// Whether the pull request is a draft (`true` or `false`), for a host
/// whose event file does not say; GitHub's event payload is read otherwise.
const PR_DRAFT_ENV: &str = "CODEFLOW_PR_DRAFT";

/// Whether the pull request under check is a draft (TSK-451): the explicit
/// `CODEFLOW_PR_DRAFT`, else GitHub's `pull_request.draft` in the event
/// file. Unknown reads as ready, so a missing citation is reported.
fn pr_is_draft(environment: &BTreeMap<String, String>) -> bool {
    if let Some(value) = environment.get(PR_DRAFT_ENV) {
        return value == "true";
    }
    let Some(path) = environment.get("GITHUB_EVENT_PATH") else {
        return false;
    };
    // An event file that cannot be read or parsed proves no draft, so the
    // pull request is judged as ready, the side that reports.
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(event) => event["pull_request"]["draft"] == serde_json::Value::Bool(true),
            Err(_) => false,
        },
        Err(_) => false,
    }
}

/// A violation tagged with the commit it came from (`None` for branch-name and
/// PR-body findings, which are not per-commit).
struct TaggedViolation {
    sha: Option<String>,
    violation: Violation,
}

/// One commit in the range: its full sha, full message (subject + body), and
/// the files it touches (for the contract-surface tripwire, ADR-0020).
struct CommitRecord {
    sha: String,
    message: String,
    files: Vec<String>,
    /// A merge commit gets only the policy-character rule (ADR-0067); the
    /// conventional-format rules have always skipped merges in CI.
    is_merge: bool,
}

/// How the base..head range was resolved, for an honest one-line report.
struct DetectedRange {
    /// Base ref candidates, tried in order (first that resolves wins).
    base_candidates: Vec<String>,
    /// Head ref.
    head: String,
    head_source: &'static str,
    source: RangeSource,
}

enum RangeSource {
    Platform(&'static str),
    DefaultBranch(String),
    ProtectedBranches,
}

impl std::fmt::Display for RangeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Platform(source) => f.write_str(source),
            // An environment value naming a branch: shown escaped (TSK-388).
            Self::DefaultBranch(branch) => write!(
                f,
                "CODEFLOW_DEFAULT_BRANCH '{}' (fallback)",
                codeflow_core::git::display_text(branch)
            ),
            Self::ProtectedBranches => f.write_str("policy protected branches (fallback)"),
        }
    }
}

struct CommitRangeEvaluation {
    /// The resolved base, when the commits were enumerated; the change
    /// class is read from it (TSK-135). `None` leaves the class unknown.
    base_sha: Option<String>,
    violations: Vec<TaggedViolation>,
    ran: bool,
    /// The added-lines policy-character check (ADR-0067): `None` when the
    /// rule is inactive, `Some(true)` when it ran, `Some(false)` when it could
    /// not (unresolved range or a failed diff), which is not a pass.
    added_lines_ran: Option<bool>,
    breaking_commit: bool,
    /// Set when the step deadline expired mid-range: `(processed, total, elapsed)`.
    timed_out: Option<(usize, usize, Duration)>,
}

/// One line a commit range adds under a policy-character tree (ADR-0067).
#[derive(Debug, PartialEq, Eq)]
struct AddedLine {
    path: String,
    line: usize,
    text: String,
    /// The new-side blob id from the patch's `index` line, which decides
    /// binary content without resolving the path.
    blob: Option<String>,
}

/// Validate the policy before verifying anything: `false` (after naming each
/// offending key) when it is invalid; deprecated keys are warned about.
fn policy_verifiable(root: &Path) -> bool {
    if let Err(errors) = policy_schema::validate_policy(root) {
        report_invalid_policy(&errors);
        return false;
    }
    for warning in policy_schema::deprecation_warnings(root)
        .into_iter()
        .filter(|warning| policy_schema::first_unsupported_warning(&warning.text))
    {
        eprintln!("{}", warning.line("codeflow ci", "warning"));
    }
    true
}

/// Snapshot CI text inputs once. OS bytes reach the reader and malformed text
/// refuses run before branch, range, event or PR-body defaults are selected.
fn ci_environment(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for key in [
        "GITHUB_BASE_REF",
        "GITHUB_HEAD_REF",
        "GITHUB_EVENT_NAME",
        "CI_MERGE_REQUEST_DIFF_BASE_SHA",
        "CI_MERGE_REQUEST_TARGET_BRANCH_SHA",
        "CI_COMMIT_SHA",
        "BITBUCKET_PR_DESTINATION_COMMIT",
        "BITBUCKET_COMMIT",
        "CODEFLOW_DEFAULT_BRANCH",
        "CI_MERGE_REQUEST_TARGET_BRANCH_NAME",
        "BITBUCKET_PR_DESTINATION_BRANCH",
        "CI_MERGE_REQUEST_SOURCE_BRANCH_NAME",
        "CI_COMMIT_REF_NAME",
        "BITBUCKET_BRANCH",
        "CI_MERGE_REQUEST_IID",
        "BITBUCKET_PR_ID",
        "CI_PIPELINE_SOURCE",
        "GITHUB_EVENT_PATH",
        PR_DRAFT_ENV,
        PR_BODY_ENV,
        STEP_TIMEOUT_ENV,
    ] {
        if let Some(value) = env(key) {
            let value = value
                .into_string()
                .map_err(|_| format!("cannot read {key} as UTF-8"))?;
            values.insert(key.to_string(), value);
        }
    }
    Ok(values)
}

/// Run `codeflow ci`, then print the hosted report's authority line when
/// the policy workflow named its host-rules file (TSK-1177 AC-2). The line
/// follows the content verdict on every exit and never changes the code.
pub fn run(args: &CiArgs) -> i32 {
    let code = run_checks(args);
    authority_line::print_from_env();
    flush_stdout();
    code
}

#[allow(clippy::too_many_lines)] // linear check dispatch; each check lives in its own module
fn run_checks(args: &CiArgs) -> i32 {
    let _judgment = codeflow_core::workgraph::history::judgment();
    if args.read_release_impact {
        return read_release_impact();
    }
    // Taken out of the environment before anything starts, so no process
    // this run starts inherits the token (TSK-1252).
    let run_token = RunToken::take();
    let environment = match ci_environment(|key| std::env::var_os(key)) {
        Ok(environment) => environment,
        Err(error) => {
            eprintln!(
                "codeflow ci: {}",
                codeflow_core::git::display_message(&error)
            );
            return 2;
        }
    };
    let step_timeout = match resolve_step_timeout(args, &environment) {
        Ok(limit) => limit,
        Err(error) => {
            eprintln!(
                "codeflow ci: {}",
                codeflow_core::git::display_message(&error)
            );
            return 2;
        }
    };
    let arm_watchdog = true;
    let root = match super::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("codeflow: {error}", error = crate::cmd::shown(&error));
            return 2;
        }
    };
    // An invalid policy cannot verify the consumer's intent — fail loudly,
    // naming each offending key, rather than silently verify against the
    // built-in defaults, which could pass a range the real (mistyped) policy
    // meant to block. Exit 2, the existing could-not-verify-in-full code.
    if !policy_verifiable(&root) {
        return 2;
    }
    // Reuse the exact loader the hooks use (charter D7). Bootstrap grace is
    // moot here: the pre-first-commit window cannot occur in CI, which always
    // has history — CI is the authoritative, always-armed perimeter. The
    // working copy's policy only finds the range; the range is judged with
    // the policy at its base (see `judging_policy`).
    let (working, _armed) = match Policy::load_effective(&root) {
        Ok(value) => value,
        Err(error) => {
            eprintln!(
                "codeflow: cannot read policy: {}",
                codeflow_core::git::display_message(&error)
            );
            return 2;
        }
    };

    // Resolve names and pin revisions once before any range rule runs.
    let context = match context::resolve(&root, args, &environment, &working.git.protected_branches)
    {
        Ok(context) => context,
        Err(error) => {
            eprintln!(
                "codeflow ci: {}",
                codeflow_core::git::display_message(&error)
            );
            return 2;
        }
    };
    let context::Context {
        head,
        base: base_sha,
        base_candidates,
        named_base,
        range_source,
        branch,
        into,
        target: line_target,
    } = context;
    if let Some(code) = adopter::check_head_config(&root, &head) {
        return code;
    }

    let pr_body = {
        let step = args.pr_body_file.as_ref().map(|_| {
            StepGuard::start(
                "pr-body-input",
                step_timeout,
                arm_watchdog,
                Duration::ZERO,
                args.blocking_rules_out.as_deref(),
            )
        });
        let body = match resolve_pr_body(args, &environment) {
            Ok(body) => body,
            Err(e) => {
                // The flag explicitly requested the check — failing open would
                // silently skip what the caller asked to verify.
                eprintln!("codeflow ci: error: {e}", e = crate::cmd::shown(&e));
                return 2;
            }
        };
        if let Some(step) = step {
            if let Err(violation) = step.finish(None) {
                let tagged = [TaggedViolation {
                    sha: None,
                    violation,
                }];
                if let Some(out) = &args.blocking_rules_out {
                    write_blocking_rules(out, &tagged);
                }
                flush_stdout();
                return report(&tagged, &[], &[]);
            }
        }
        body
    };

    // Every range reader below, including body-less, task-less CI, shares
    // this refusal. A history error is never a skipped check or clean range.
    if let Err(error) = codeflow_core::workgraph::history::check_command(&root) {
        eprintln!(
            "codeflow ci: {}",
            codeflow_core::git::display_message(&error)
        );
        return 2;
    }
    let split = match split_range(&root, args.commits_from.as_deref(), base_sha.as_deref()) {
        Ok(value) => value,
        Err(error) => {
            eprintln!(
                "codeflow ci: {}",
                codeflow_core::git::display_message(&error)
            );
            return 2;
        }
    };
    let Ok(authority) = judging::select(
        &root,
        args.policy_from.as_deref(),
        base_sha.as_deref(),
        split,
    ) else {
        return 2;
    };
    let Some(judging) = judging_policy(&root, authority.as_ref(), working) else {
        return 2;
    };
    note_lowered_security_levels(&root, &judging.raw, &head);
    if let Some(authority) = authority.as_ref() {
        note_changed_setup_hook(&root, authority.sha(), &head);
    }
    let configured = &judging.policy.git;
    let mut tagged: Vec<TaggedViolation> = Vec::new();
    let adoption = match adopter::resolve(
        &root,
        configured,
        &judging.raw,
        &judging.profiles,
        &args.actor,
        &branch,
        pr_body.is_some(),
    ) {
        Ok(adoption) => adoption,
        Err(error) => {
            eprintln!(
                "codeflow ci: {}",
                codeflow_core::git::display_message(&error)
            );
            return 2;
        }
    };
    let git = &adoption.git;
    // A trusted profile names the unit before classification reads the body.
    let pr_body = pr_body.map(|body| adopter::supply_task(adoption.profile.as_ref(), &body));
    tagged.extend(
        adoption
            .violations
            .iter()
            .cloned()
            .map(|violation| TaggedViolation {
                sha: None,
                violation,
            }),
    );

    // Track what actually executed — the summary must not claim more.
    let mut ran: Vec<&str> = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    let policy_only = args.run_level.is_some_and(|level| !level.is_active());

    let fail_on_timeout = |tagged: &mut Vec<TaggedViolation>,
                           ran: &[&str],
                           skipped: &[&str],
                           violation: Violation|
     -> i32 {
        tagged.push(TaggedViolation {
            sha: None,
            violation,
        });
        if let Some(running) = args.run_level {
            run_under(running, &judging.raw, tagged);
        }
        if let Some(out) = &args.blocking_rules_out {
            write_blocking_rules(out, tagged);
        }
        flush_stdout();
        report(tagged, ran, skipped)
    };

    // --- commit-range checks ---------------------------------------------
    // Every path the range touches, for the PR-structure docs-only test.
    // `None` = the range could not be resolved (unknown = code, conservative).
    if split {
        let from = args.commits_from.as_deref().unwrap_or_default();
        let from = match rev_parse(&root, from) {
            Ok(value) => value.unwrap_or_else(|| from.to_string()),
            Err(error) => {
                eprintln!(
                    "codeflow ci: {}",
                    codeflow_core::git::display_message(&error)
                );
                return 2;
            }
        };
        let others = base_sha.as_deref().map_or_else(
            || "an unresolved base".to_string(),
            |base| format!("{}..{head} (the base)", short(base)),
        );
        println!(
            "codeflow ci: the commit checks run over {}..{head} (--commits-from), the other checks over {others}",
            short(&from)
        );
        flush_stdout();
    }
    let (commit_bases, commit_source) = args.commits_from.clone().map_or_else(
        || (base_candidates.clone(), range_source.clone()),
        |from| (vec![from], "--commits-from".to_string()),
    );
    let step = StepGuard::start(
        "commit-range",
        step_timeout,
        arm_watchdog,
        COOPERATIVE_WATCHDOG_GRACE,
        args.blocking_rules_out.as_deref(),
    );
    let range = evaluate_commit_range(
        &root,
        &commit_bases,
        &head,
        &commit_source,
        git,
        step_timeout,
    );
    flush_stdout();
    if let Some((processed, total, elapsed)) = range.timed_out {
        step.finish_timed_out(elapsed);
        let violation = step_timeout_violation(
            STEP_TIMEOUT_RULE,
            "commit-range",
            Some((processed, total)),
            elapsed,
            step_timeout,
        );
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }
    tagged.extend(range.violations);
    if range.ran {
        ran.push("commit");
    } else {
        skipped.push("commit");
    }
    match range.added_lines_ran {
        Some(true) => ran.push("added-lines"),
        Some(false) => skipped.push("added-lines"),
        None => {}
    }
    if let Err(violation) = step.finish(None) {
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }

    let step = StepGuard::start(
        "conflict-markers",
        step_timeout,
        arm_watchdog,
        Duration::ZERO,
        args.blocking_rules_out.as_deref(),
    );
    conflict_markers::dispatch(
        &root,
        git,
        range.base_sha.as_deref(),
        &head,
        &mut tagged,
        &mut ran,
    );
    if let Err(violation) = step.finish(None) {
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }

    // Like the workflow check below, this judges base..head: a version the
    // target already carries is not this change's. The step exists only where
    // the project turned the check on and the range resolved; the commit row
    // has already reported a range that did not.
    if !policy_only {
        if let (true, Some(base)) = (git.changelog_standard.is_active(), base_sha.as_deref()) {
            let step = StepGuard::start(
                "changelog",
                step_timeout,
                arm_watchdog,
                Duration::ZERO,
                args.blocking_rules_out.as_deref(),
            );
            changelog::dispatch(
                &root,
                git.changelog_standard,
                base,
                &head,
                changelog::Declared::read(pr_body.as_deref(), range.breaking_commit),
                &mut tagged,
                &mut ran,
            );
            if let Err(violation) = step.finish(None) {
                return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
            }
        }

        // What this change does to the workflows is base..head; the wider
        // commit range `--commits-from` selects (pre-push) also holds commits
        // the target already carries, whose workflow edits are not this one's.
        let step = StepGuard::start(
            "workflow-change",
            step_timeout,
            arm_watchdog,
            Duration::ZERO,
            args.blocking_rules_out.as_deref(),
        );
        workflow_change::dispatch(&root, base_sha.as_deref(), &head, &mut tagged, &mut ran);
        if let Err(violation) = step.finish(None) {
            return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
        }
    }

    let step = StepGuard::start(
        "path-policy",
        step_timeout,
        arm_watchdog,
        COOPERATIVE_WATCHDOG_GRACE,
        args.blocking_rules_out.as_deref(),
    );
    let path_result = codeflow_core::hooks::path_policy::PathPolicy::from_git(configured)
        .map_err(codeflow_core::hooks::path_policy::RangeError::Failed)
        .and_then(|paths| {
            let size_and_ignore = judging::content_rules(&root, authority.as_ref())
                .map_err(codeflow_core::hooks::path_policy::RangeError::Failed)?;
            let options = codeflow_core::hooks::path_policy::RangeOptions {
                timeout: Some(step_timeout),
                on_progress: Some(&|progress| {
                    emit_progress(&format!(
                        "codeflow ci: progress: path-policy {}/{} commits ({})",
                        progress.processed,
                        progress.total,
                        format_elapsed(progress.elapsed)
                    ));
                }),
                ..codeflow_core::hooks::path_policy::RangeOptions::default()
            };
            codeflow_core::hooks::path_policy::range_with_options(
                &root,
                range.base_sha.as_deref(),
                &head,
                &paths,
                Some(&size_and_ignore),
                &options,
            )
        });
    match path_result {
        Ok(paths) => {
            for note in paths.notes {
                eprintln!("codeflow ci: {}", super::shown(&note));
            }
            tagged.extend(
                paths
                    .violations
                    .into_iter()
                    .map(|violation| TaggedViolation {
                        sha: None,
                        violation,
                    }),
            );
            if configured.path_policy.is_active() {
                ran.push("path-policy");
            }
            ran.push("size-and-ignore");
            if let Err(violation) = step.finish(None) {
                return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
            }
        }
        Err(codeflow_core::hooks::path_policy::RangeError::TimedOut(detail)) => {
            step.finish_timed_out(detail.elapsed);
            let violation = Violation::always_blocking(
                "git.path_policy",
                format!("cannot verify introduced paths: {detail}"),
                STEP_TIMEOUT_REMEDY,
            );
            return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
        }
        Err(codeflow_core::hooks::path_policy::RangeError::Failed(error)) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation: Violation::always_blocking(
                    "git.path_policy",
                    format!("cannot verify introduced paths: {error}"),
                    "repair the named policy source or Git object, then retry",
                ),
            });
            if let Err(violation) = step.finish(None) {
                return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
            }
        }
    }

    if policy_only {
        let step = StepGuard::start(
            "branch-naming",
            step_timeout,
            arm_watchdog,
            Duration::ZERO,
            args.blocking_rules_out.as_deref(),
        );
        if let Err(violation) =
            run_branch_naming_step(git, &branch, step, &mut tagged, &mut ran, &mut skipped)
        {
            return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
        }
        settle_watched_paths(&mut tagged, pr_body.as_deref());
        if let Some(running) = args.run_level {
            run_under(running, &judging.raw, &mut tagged);
        }
        if let Some(out) = &args.blocking_rules_out {
            write_blocking_rules(out, &tagged);
        }
        flush_stdout();
        return report(&tagged, &ran, &skipped);
    }

    let step = StepGuard::start(
        "destination-scope",
        step_timeout,
        arm_watchdog,
        Duration::ZERO,
        args.blocking_rules_out.as_deref(),
    );
    let destination = match args.destination.clone() {
        Some(destination) => Some(destination),
        None => match origin_url(&root) {
            Ok(url) => url,
            Err(error) => {
                eprintln!(
                    "codeflow ci: {}",
                    codeflow_core::git::display_message(&error)
                );
                return 2;
            }
        },
    };
    let run_token = run_token.bind(destination.as_deref(), |key| std::env::var(key).ok());
    if let RunToken::Withheld(why) = &run_token {
        eprintln!(
            "codeflow ci: the run's token ({TOKEN_ENV}) is not sent: {}",
            codeflow_core::git::display_message(why)
        );
    }
    let advertisement = if args.advertisement_stdin {
        let mut listed = String::new();
        if let Err(error) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut listed) {
            eprintln!(
                "codeflow ci: cannot read the destination's advertisement from stdin: {error}",
                error = crate::cmd::shown(&error)
            );
            return 2;
        }
        Some(listed)
    } else {
        None
    };
    let names = Names {
        branch: &branch,
        into: into.as_deref(),
        into_flag: args.into.as_deref(),
        destination: destination.as_deref(),
        advertisement: advertisement.as_deref(),
        candidate: match &authority {
            Some(Authority::Named(sha)) => Some(sha.as_str()),
            _ => None,
        },
        release: std::cell::OnceCell::new(),
        token: &run_token,
        // The destination lookup's limits come from the policy that judges
        // the range, read at its authority; with no authority, from the
        // local policy authority or the shipped defaults, never the working
        // copy the range can write (TSK-1301).
        limits: if authority.is_some() {
            codeflow_core::git::remote_query::QueryLimits::from_git(configured)
        } else {
            codeflow_core::git::remote_query::QueryLimits::from_authority_or_default(&root)
        },
    };
    // Resolve the shared scope before either dependent check. An unreadable
    // destination refuses once; records and acceptance cannot judge it.
    let scope_range = base_sha.as_deref().map(|base| classification::Range {
        base,
        head: &head,
        target: &line_target,
    });
    let scope_ready = match release_of(&root, &names, scope_range.as_ref()) {
        Ok(_) => true,
        Err(violation) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation,
            });
            false
        }
    };
    if let Err(violation) = step.finish(None) {
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }

    // --- work records: transitions (TSK-102), id binding and scan (TSK-101)
    let records_step_name =
        if codeflow_core::workgraph::durable_work_tracking_enabled(&root).unwrap_or(false) {
            "work-records"
        } else {
            "outcome-marker"
        };
    let step = StepGuard::start(
        records_step_name,
        step_timeout,
        arm_watchdog,
        Duration::ZERO,
        args.blocking_rules_out.as_deref(),
    );
    let target_tip = target_tip(
        &root,
        &line_target,
        args.into.as_deref(),
        &names,
        &environment,
    );
    target_containment_warning(&root, &line_target, &head, &target_tip, &names, &mut tagged);
    if scope_ready {
        record_checks(
            &root,
            &base_candidates,
            &head,
            args.baseline_from.as_deref(),
            match verified_epic_line(&root, &branch, &base_candidates, &head, &line_target) {
                Ok(value) => value,
                Err(error) => {
                    eprintln!(
                        "codeflow ci: {}",
                        codeflow_core::git::display_message(&error)
                    );
                    return 2;
                }
            },
            &names,
            &line_target,
            &target_tip,
            &mut tagged,
            &mut ran,
        );
    }
    if let Err(violation) = step.finish(None) {
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }

    // --- branch-naming check ---------------------------------------------
    let step = StepGuard::start(
        "branch-naming",
        step_timeout,
        arm_watchdog,
        Duration::ZERO,
        args.blocking_rules_out.as_deref(),
    );
    if let Err(violation) =
        run_branch_naming_step(git, &branch, step, &mut tagged, &mut ran, &mut skipped)
    {
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }

    // --- pull request classification (TSK-104) -----------------------------
    let step = StepGuard::start(
        "work-checks",
        step_timeout,
        arm_watchdog,
        Duration::ZERO,
        args.blocking_rules_out.as_deref(),
    );
    // Every product pull request has one class; tracked work runs the
    // anchored preflight for the task it names, whatever its branch.
    // The hook also supplies --into, with its advisory advertisement hand-off.
    // That remains a push, not a landing. Hosted PR metadata always wins.
    let pr_context = (args.into.is_some() && !args.advertisement_stdin)
        || is_pr_event(|key| environment.get(key).cloned());
    // A landing candidate's head judged as its line's next tip (TSK-1155):
    // the rule the pre-push hook applies to a push to the line.
    line_tip::check(
        &root,
        &line_tip::Run {
            line_tip: args.line_tip.as_deref(),
            base: base_sha.as_deref(),
            head: &head,
            merge_landing: pr_body.is_some() || pr_context,
            pushed: args.pushed_ref.is_some() || args.advertisement_stdin,
        },
        &mut tagged,
        &mut ran,
    );
    // A push of a task branch stacked on reviewed predecessor heads (SPC-013
    // R-42, issue #69); a pull request check keeps the landing rule.
    let stacked = if pr_body.is_none() && !pr_context {
        stacked_pins(&root, git, &branch, &head)
    } else {
        Vec::new()
    };
    // One checked tree diff decides what the body may leave out (TSK-135).
    // Asked only with a body. A range or project paths that cannot be read
    // stop the run, never a guessed class.
    let change = match (pr_body.as_ref(), base_sha.as_deref()) {
        (None, _) => None,
        (Some(_), None) => Some(ChangeClass::CODE),
        (Some(_), Some(base)) => {
            let inventory = match change_class::range_inventory(&root, base, &head) {
                Ok(inventory) => inventory,
                Err(error) => {
                    eprintln!(
                        "codeflow ci: {}",
                        codeflow_core::git::display_message(&error)
                    );
                    return 2;
                }
            };
            // The target side's paths come from the policy authority.
            let project = match change_class::project_paths(
                &root,
                authority.as_ref().map_or(base, Authority::sha),
            ) {
                Ok(project) => project,
                Err(error) => {
                    eprintln!(
                        "codeflow ci: {}",
                        codeflow_core::git::display_message(&error)
                    );
                    return 2;
                }
            };
            Some(change_class::classify(Some(&inventory), &project))
        }
    };
    let work_class = if scope_ready {
        work_checks(
            &root,
            git,
            pr_body.as_deref(),
            pr_context,
            &names,
            &base_candidates,
            &head,
            &line_target,
            target_tip.as_ref().ok(),
            &stacked,
            &mut tagged,
            &mut ran,
        )
    } else {
        None
    };

    let level = git.work_planning_level();
    let own_task = own_branch_preflight(
        &root,
        &branch,
        &head,
        &stacked,
        level,
        work_class
            .as_ref()
            .is_some_and(classification::Class::is_secret_scan_exemption),
        &mut tagged,
        &mut ran,
    );
    // The visible workgraph is checked once for tracked work, whether the
    // task comes from the branch or from the `Task:` line (TSK-133).
    if own_task
        || work_class
            .as_ref()
            .and_then(classification::Class::task_id)
            .is_some()
    {
        visible_graph_check(&root, level, &mut tagged, &mut ran);
    }
    flush_stdout();
    if let Err(violation) = step.finish(None) {
        return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
    }

    // --- PR-body check ----------------------------------------------------
    // A Bitbucket PR without a body channel was warned about when resolving
    // the body; record it so the summary never reads as a full pass.
    if pr_body.is_none()
        && environment
            .get("BITBUCKET_PR_ID")
            .is_some_and(|value| !value.is_empty())
    {
        skipped.push("PR-body");
    }
    if let Some(body) = &pr_body {
        let step = StepGuard::start(
            "pr-body",
            step_timeout,
            arm_watchdog,
            Duration::ZERO,
            args.blocking_rules_out.as_deref(),
        );
        let body = adopter::supply_sections(adoption.profile.as_ref(), body);
        let class = change.unwrap_or(ChangeClass::CODE);
        // The hosted workflows pass the base as a commit id, so the branch
        // the pull request merges into (`--into`, or the host's PR-target
        // environment) decides protection as much as a named base does.
        let protected = match named_base.iter().try_fold(false, |found, base| {
            if found {
                Ok(true)
            } else {
                protected_base(&root, git, base)
            }
        }) {
            Ok(protected) => protected,
            Err(error) => {
                eprintln!(
                    "codeflow ci: {}",
                    codeflow_core::git::display_message(&error)
                );
                return 2;
            }
        } || git.branch_is_protected(&line_target);
        tagged.extend(evaluate_pr_checks(
            git,
            &body,
            class,
            range.breaking_commit,
            protected,
        ));
        // The quick run is owed only where `codeflow test` is configured.
        // A test config that cannot be stat'ed for a reason other than its
        // absence counts as configured, the side that reports.
        let configured = !matches!(
            std::fs::symlink_metadata(root.join(".codeflow/test-config.json")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        let owes_quick = configured && !pr_is_draft(&environment);
        tagged.extend(
            pr_body::quick_citation(git, &body, class, !owes_quick)
                .into_iter()
                .map(|violation| TaggedViolation {
                    sha: None,
                    violation,
                }),
        );
        ran.push("PR-body");
        if let Err(violation) = step.finish(None) {
            return fail_on_timeout(&mut tagged, &ran, &skipped, violation);
        }
    }

    settle_watched_paths(&mut tagged, pr_body.as_deref());
    if let Some(running) = args.run_level {
        run_under(running, &judging.raw, &mut tagged);
    }
    if let Some(out) = &args.blocking_rules_out {
        write_blocking_rules(out, &tagged);
    }
    flush_stdout();
    report(&tagged, &ran, &skipped)
}

/// The blocking findings' rule ids, one per line, for the pre-push hook's
/// refusal record. Best effort: the hook then names only its own rule.
fn write_blocking_rules(out: &Path, tagged: &[TaggedViolation]) {
    let mut rules: Vec<&str> = Vec::new();
    for t in tagged
        .iter()
        .filter(|t| t.violation.level == PolicyLevel::Block)
    {
        if !rules.contains(&t.violation.rule.as_str()) {
            rules.push(&t.violation.rule);
        }
    }
    let mut text = rules.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(out)
        .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
}

/// The contract-surface findings under the pull request's Release impact
/// (TSK-147 AC-4): a body that states `Breaking: no` with a `Rationale`
/// settles them; with no body they print as notes pointing at those fields;
/// any other body keeps them as warnings.
fn settle_watched_paths(tagged: &mut Vec<TaggedViolation>, body: Option<&str>) {
    let watched = |t: &TaggedViolation| t.violation.rule == git_hook::WATCHED_PATH_RULE;
    match body {
        Some(body) if pr_body::declares_no_break(body) => tagged.retain(|t| !watched(t)),
        Some(_) => {}
        None => {
            let (notes, kept): (Vec<TaggedViolation>, Vec<TaggedViolation>) =
                std::mem::take(tagged).into_iter().partition(watched);
            *tagged = kept;
            for t in notes {
                let text = match &t.sha {
                    Some(sha) => format!("{} in {}", t.violation.message, short(sha)),
                    None => t.violation.message,
                };
                let note = codeflow_core::remedy::Finding::new(text, t.violation.remedy);
                eprintln!("{}", note.line("codeflow ci", "note"));
            }
        }
    }
}

/// Run the branch-naming step, shared between full CI and policy-only push runs.
fn run_branch_naming_step(
    git: &GitPolicy,
    branch: &str,
    step: StepGuard,
    tagged: &mut Vec<TaggedViolation>,
    ran: &mut Vec<&str>,
    skipped: &mut Vec<&str>,
) -> Result<(), Violation> {
    if branch.is_empty() {
        let finding = codeflow_core::remedy::Finding::new(
            "no branch name resolved; branch-naming check skipped",
            codeflow_core::remedy::CI_BRANCH_UNRESOLVED.remedy(),
        );
        println!("{}", finding.line("codeflow ci", "note"));
        skipped.push("branch-naming");
    } else {
        println!(
            "codeflow ci: branch '{}'",
            codeflow_core::git::display_text(branch)
        );
        if let Some(v) = evaluate_branch(git, branch) {
            tagged.push(v);
        }
        ran.push("branch-naming");
    }
    flush_stdout();
    step.finish(None)
}

/// Lower each finding to its effective level under the running plane's
/// rule, and say so on the finding (R-80). When the running plane is
/// inactive (`off` or `allow`), only findings that keep an active level
/// remain.
fn run_under(
    running: PolicyLevel,
    raw: &Result<Option<serde_json::Value>, String>,
    tagged: &mut Vec<TaggedViolation>,
) {
    tagged.retain_mut(|t| {
        let level = t.violation.level_under(running, raw);
        if !level.is_active() {
            return false;
        }
        if level != t.violation.level {
            // Only the footer's own rule lowers a finding below both levels.
            let why = if level == running {
                format!("the running plane's rule is {running}")
            } else {
                "before a push this rule keeps its earlier level".to_string()
            };
            t.violation.message = format!(
                "{} (printed at {level}: {why}; CI applies {})",
                t.violation.message, t.violation.level
            );
            t.violation.level = level;
        }
        true
    });
}

fn parse_level(text: &str) -> Result<PolicyLevel, String> {
    match text {
        "block" => Ok(PolicyLevel::Block),
        "warn" => Ok(PolicyLevel::Warn),
        "allow" => Ok(PolicyLevel::Allow),
        "off" => Ok(PolicyLevel::Off),
        other => Err(format!("unknown level '{other}' (block, warn, allow, off)")),
    }
}

/// Whether the range is a release head and a release range (SPC-013
/// R-120), which the release checks judge: a release head always, and with
/// no body also a range into a release branch. The scope is asked once per
/// run, under any release pattern the default target's policy names, and
/// only for a range that resolves; the acceptance check asks it for that
/// range anyway. A failed read is the finding to report.
fn release_of(
    root: &Path,
    names: &Names<'_>,
    range: Option<&classification::Range<'_>>,
) -> Result<Option<(bool, bool)>, Violation> {
    let tracks = range
        .map(|range| range_tracks_work(root, range))
        .transpose()
        .map_err(tracking_state_violation)?
        .unwrap_or(false);
    if !tracks {
        return Ok(None);
    }
    acceptance::release_scope(root, names)
        .map(|scope| scope.map(|(_, scope)| (scope.head, scope.release())))
        .map_err(acceptance::scope_refusal)
}

/// Pull request classification (TSK-104), which needs the body, and
/// acceptance bound to the reviewed commit (TSK-105), which runs for any
/// range: a completion is bound to the head it lands with. A completed
/// task's Reviews row is derived from its block (issue 121, TSK-451).
/// Returns the validated work class for the visible-workgraph and
/// own-branch checks.
#[allow(clippy::too_many_arguments)] // The run's shared state, passed once.
fn work_checks<'a>(
    root: &Path,
    git: &GitPolicy,
    pr_body: Option<&str>,
    pr_context: bool,
    names: &Names<'_>,
    base_candidates: &'a [String],
    head: &str,
    line_target: &str,
    receiving_tip: Option<&ReceivingTip>,
    stacked: &[ReviewedPin],
    tagged: &mut Vec<TaggedViolation>,
    ran: &mut Vec<&'a str>,
) -> Option<classification::Class> {
    let base = match resolve_base(root, base_candidates) {
        Ok(value) => value,
        Err(error) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation: tracking_state_violation(error),
            });
            return None;
        }
    };
    let range_parts = base.as_deref().map(|base| classification::Range {
        base,
        head,
        target: line_target,
    });
    let branch = names.branch;
    let release = match release_of(root, names, range_parts.as_ref()) {
        Ok(release) => release,
        Err(violation) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation,
            });
            return None;
        }
    };
    let release_head = release.is_some_and(|(head, _)| head);
    let release_range = release.is_some_and(|(_, range)| range);
    let class = if let Some(body) = pr_body {
        let release = if release_head {
            let owner = match range_parts
                .as_ref()
                .map(|range| acceptance::release_owner(root, range, names))
                .transpose()
            {
                Ok(value) => value.flatten(),
                Err(error) => {
                    tagged.push(TaggedViolation {
                        sha: None,
                        violation: tracking_state_violation(error),
                    });
                    return None;
                }
            };
            Some(classification::ReleaseHead { owner })
        } else {
            None
        };
        classification::dispatch(
            root,
            git,
            body,
            branch,
            range_parts.as_ref(),
            release.as_ref(),
            names.candidate,
            tagged,
            ran,
        )
    } else {
        // A pull request whose host did not supply the body is still judged
        // on its line; a plain push is not classified (TSK-104). Either
        // way, a branch that carries its task is held to the journey rule,
        // which needs only the record and the range, so the pre-push hook
        // reaches the verdict the pull request check gives (TSK-223).
        if pr_context && !release_range {
            classification::bodyless_line_check(root, branch, range_parts.as_ref(), tagged, ran);
        }
        classification::cancellation_push_check(root, branch, range_parts.as_ref(), tagged);
        classification::branch_journey(
            root,
            git,
            branch,
            range_parts.as_ref(),
            stacked,
            tagged,
            ran,
        );
        None
    };
    acceptance::dispatch(
        root,
        git,
        // The pre-push hand-off: the hook's advertisement, no pull request.
        names.advertisement.is_some() && !pr_context && pr_body.is_none(),
        pr_body,
        range_parts.as_ref(),
        receiving_tip,
        names,
        class.as_ref(),
        stacked,
        tagged,
        ran,
    );
    tagged.extend(tracked_review(
        root,
        git,
        pr_body,
        class.as_ref(),
        range_parts.as_ref(),
        head,
    ));
    class
}

/// Release acceptance applies only where durable tracking is enabled. All
/// consulted states must be readable; a false result never hides a reader error.
fn range_tracks_work(root: &Path, range: &classification::Range<'_>) -> Result<bool, String> {
    let checkout_and_base = classification::tracking_on(root, Some(range))?;
    let head = codeflow_core::workgraph::durable_work_tracking_enabled_at(root, range.head)?;
    Ok(checkout_and_base || head)
}

/// A completed task's Reviews row is derived from its acceptance block, the
/// one completion record (TSK-451): `codeflow ci` prints the row, passes a
/// body whose Reviews section is left out or only points at the record, and
/// warns when a row names another commit or verdict (issue 121). The record
/// is read at `head`; no active block means the task is still in progress.
/// A row agrees by the strict `review_names_revision` (the full commit, a
/// verdict cell of exactly `approved` or `approve`); `work claim --on` reads
/// its pin with the permissive `reviewed_revisions` (prose verdicts,
/// abbreviations).
fn tracked_review(
    root: &Path,
    git: &GitPolicy,
    body: Option<&str>,
    class: Option<&classification::Class>,
    range: Option<&classification::Range<'_>>,
    head: &str,
) -> Option<TaggedViolation> {
    let (Some(body), Some(task_id)) = (body, class.and_then(classification::Class::review_task))
    else {
        return None;
    };
    // A redaction records its own review and preserves the original
    // completion's provenance; it does not claim a new completion.
    let redaction = range.is_some_and(|range| {
        codeflow_core::workgraph::acceptance::records_redaction(root, range.base, head, task_id)
            .unwrap_or(false)
    });
    if redaction {
        None
    } else {
        review_row_check(root, git, body, head, task_id).map(|violation| TaggedViolation {
            sha: None,
            violation,
        })
    }
}

fn review_row_check(
    root: &Path,
    git: &GitPolicy,
    body: &str,
    head: &str,
    task_id: &str,
) -> Option<Violation> {
    use codeflow_core::workgraph::record_text::acceptance_blocks;
    let path = format!("project-management/tasks/{task_id}.md");
    // OS text rule (issue 79): the record is read strictly. One that cannot
    // be read or is not UTF-8 refuses; only a record the head does not hold
    // has no row to check.
    let record = match codeflow_core::workgraph::acceptance::text_at(root, head, &path) {
        Ok(Some(record)) => record,
        Ok(None) => return None,
        Err(error) => {
            return Some(Violation::new(
                codeflow_core::workgraph::acceptance::BINDING_RULE,
                git.work_records_level(),
                format!("cannot read {task_id}'s record to check its review row: {error}"),
                codeflow_core::remedy::REVIEW_ROW_BINDING.with(&[("sha", head)]),
            ))
        }
    };
    let block = acceptance_blocks(&record)
        .into_iter()
        .filter(|block| !block.is_superseded())
        .filter_map(|block| block.parsed.ok())
        .next_back()?;
    let reviewed = block.reviewed;
    let heading = adoption::mapped_sections(git, &["Reviews".into()]).remove(0);
    // TSK-451: the acceptance block is the completion record, so the row is
    // derived from it and printed; the body need not repeat it.
    let seat = block
        .review
        .split([',', ';'])
        .next()
        .unwrap_or_default()
        .trim_matches([' ', '\t']);
    println!(
        "codeflow ci: {heading} row derived from {task_id}'s acceptance block: | {} | whole unit at {reviewed} | {} |",
        codeflow_core::git::display_text(seat),
        codeflow_core::git::display_text(&block.verdict)
    );
    // A section left out, or one that names no commit and approves nothing
    // (a pointer to the record, or `None: <reason>`), defers to the block.
    if pr_body::reviews_record_none(body, &heading)
        || pr_body::review_names_revision(body, &heading, &reviewed)
    {
        return None;
    }
    // A row naming another commit or verdict disagrees with the record: it
    // is reported, never blocking, since the block is what binds.
    let level = match git.work_records_level() {
        PolicyLevel::Block => PolicyLevel::Warn,
        other => other,
    };
    Some(Violation::new(
        codeflow_core::workgraph::acceptance::BINDING_RULE,
        level,
        format!(
            "{task_id}'s acceptance block binds the reviewed commit {reviewed}, and the {heading} section has no row approving it; the row derived from the block is the record"
        ),
        codeflow_core::remedy::REVIEW_ROW_BINDING.with(&[("sha", &reviewed)]),
    ))
}

/// The durable-record rows of the dispatch, in their append-only order
/// (SPC-013 R-42): transitions, then the id registry's merge rule.
#[allow(clippy::too_many_arguments)] // The run's shared state, passed once.
fn record_checks(
    root: &Path,
    base_candidates: &[String],
    head: &str,
    authority: Option<&str>,
    on_line: bool,
    names: &Names<'_>,
    line_target: &str,
    target_tip: &Result<ReceivingTip, NoTarget>,
    tagged: &mut Vec<TaggedViolation>,
    ran: &mut Vec<&str>,
) {
    // On a release range, the records it brings are judged where each was
    // introduced on its line (SPC-013 R-120).
    let base = match resolve_base(root, base_candidates) {
        Ok(value) => value,
        Err(error) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation: tracking_state_violation(error),
            });
            return;
        }
    };
    let brought = if let Some(base) = base {
        let range = classification::Range {
            base: &base,
            head,
            target: line_target,
        };
        let tracks = match range_tracks_work(root, &range) {
            Ok(tracks) => tracks,
            Err(error) => {
                tagged.push(TaggedViolation {
                    sha: None,
                    violation: tracking_state_violation(error),
                });
                return;
            }
        };
        if tracks {
            match acceptance::brought(root, &range, names) {
                Ok(brought) => brought,
                Err(error) => {
                    tagged.push(TaggedViolation {
                        sha: None,
                        violation: work_records::block(format!(
                            "cannot read the record range: {error}"
                        )),
                    });
                    return;
                }
            }
        } else {
            None
        }
    } else {
        None
    };
    work_records::dispatch(
        root,
        base_candidates,
        head,
        authority,
        on_line,
        brought.as_ref(),
        target_tip,
        tagged,
        ran,
    );
    id_registry::dispatch(root, base_candidates, head, tagged, ran);
}

/// The tip of `target`, the branch the range lands on, which the Outcome
/// adoption marker is judged against (TSK-435). It comes from an identity
/// the change cannot choose, never from `--base`, which the pre-push hook
/// sets to a merge-base and any caller can set to any commit, and never
/// from a ref the change's author can write without a fetch:
///
/// - the destination's advertisement the pre-push hook hands over, for the
///   target the hook names with `--into` (`handed`), by the same rule that
///   bounds the push's range, else the destination's default branch; a
///   declaration the range rejected never names it, and a destination with
///   no branch holds no list, so it refuses;
/// - the hosting platform's target commit (GitLab
///   `CI_MERGE_REQUEST_TARGET_BRANCH_SHA`, Bitbucket
///   `BITBUCKET_PR_DESTINATION_COMMIT`);
/// - otherwise the target's remote-tracking ref, which GitHub's checkout
///   and the shipped GitLab and Bitbucket jobs fetch, then its local
///   branch. These sources stay distinct for the acceptance exception.
///
/// A target with no tip from these sources is never treated as absent:
/// without it the head's own list would decide its own exemptions. The
/// error says what is missing and how to supply it, and the check refuses.
fn target_tip(
    root: &Path,
    target: &str,
    handed: Option<&str>,
    names: &Names<'_>,
    environment: &BTreeMap<String, String>,
) -> Result<ReceivingTip, NoTarget> {
    if let (Some(url), Some(listed)) = (names.destination, names.advertisement) {
        let destination = codeflow_core::workgraph::release_line::from_advertisement(url, listed)
            .map_err(NoTarget::read)?
            .with_limits(names.limits);
        let branch = match handed {
            Some(handed) => named_branch(handed).unwrap_or_else(|| handed.to_string()),
            None => match &destination.default {
                Some((name, _)) => name.clone(),
                None => {
                    return Err(NoTarget {
                        message: "the destination has no branch yet, so it holds no list to judge the marker against".into(),
                        remedy: "push the branch this work lands on to the destination first, then push this branch".into(),
                    })
                }
            },
        };
        let shown = codeflow_core::git::display_text(&branch);
        let advertised = destination
            .heads
            .iter()
            .chain(destination.default.iter())
            .any(|(name, _)| *name == branch);
        if !advertised {
            return Err(NoTarget {
                message: format!(
                    "the destination does not advertise the target branch '{shown}', so it holds no list to judge the marker against"
                ),
                remedy: format!(
                    "push '{shown}' to this destination before the work that lands on it (a new line goes first), or push to the destination that holds it; a fork fetches the upstream '{shown}' and pushes it to the fork first"
                ),
            });
        }
        return codeflow_core::workgraph::release_line::advertised_tip_here(
            root,
            &destination,
            &branch,
        )
        .map(|tip| ReceivingTip {
            sha: tip.to_string(),
            source: ReceivingTipSource::Advertisement,
        })
        .map_err(NoTarget::read);
    }
    for key in [
        "CI_MERGE_REQUEST_TARGET_BRANCH_SHA",
        "BITBUCKET_PR_DESTINATION_COMMIT",
    ] {
        if let Some(sha) = environment.get(key).filter(|sha| !sha.is_empty()) {
            return rev_parse(root, sha)
                .map_err(NoTarget::read)?
                .map(|sha| ReceivingTip {
                    sha,
                    source: ReceivingTipSource::PlatformPin,
                })
                .ok_or_else(|| NoTarget {
                    message: format!("{key} '{sha}' names no commit here"),
                    remedy: "fetch the target commit the platform names into this clone, then rerun `codeflow ci`".into(),
                });
        }
    }
    let branch = named_branch(target).unwrap_or_else(|| target.to_string());
    let anchors = [
        (
            format!("refs/remotes/origin/{branch}"),
            ReceivingTipSource::TrackingRef,
        ),
        (format!("refs/heads/{branch}"), ReceivingTipSource::LocalRef),
    ];
    for (anchor, source) in anchors {
        if let Some(sha) = rev_parse(root, &anchor).map_err(NoTarget::read)? {
            return Ok(ReceivingTip { sha, source });
        }
    }
    let shown = codeflow_core::git::display_text(&branch);
    let remedy = if origin_url(root).map_err(NoTarget::read)?.is_some() {
        format!(
            "fetch it (`git fetch origin {shown}`), or name the branch this work lands on with `--into <branch>`"
        )
    } else {
        format!(
            "a repository with no remote judges the marker against its local '{shown}': create that branch, or name the branch this work lands on with `--into <branch>`"
        )
    };
    Err(NoTarget {
        message: format!(
            "the tip of the target branch '{shown}' cannot be resolved here, so no list exists to judge the marker against"
        ),
        remedy,
    })
}

/// Why the target's tip, the Outcome marker's authority, is not available,
/// and how the user supplies it.
pub(super) struct NoTarget {
    pub(super) message: String,
    pub(super) remedy: String,
}

/// Review-time drift is advisory, independently of planning admission.
fn target_containment_warning(
    root: &Path,
    target: &str,
    head: &str,
    tip: &Result<ReceivingTip, NoTarget>,
    names: &Names<'_>,
    tagged: &mut Vec<TaggedViolation>,
) {
    let result = (|| -> Result<Option<(String, String)>, String> {
        // Reuse the live destination answer already obtained for the range.
        // A failed remote read never makes an older tracking ref current.
        let live = match names.release.get() {
            Some(Err(_)) => return Err("the target's remote scope could not be verified".into()),
            Some(Ok(Some((destination, _)))) if destination.url.is_some() => {
                let branch = named_branch(target).unwrap_or_else(|| target.to_string());
                Some(
                    codeflow_core::workgraph::release_line::advertised_tip_here(
                        root,
                        destination,
                        &branch,
                    )?
                    .to_string(),
                )
            }
            _ => None,
        };
        let tip = match live.as_ref() {
            Some(tip) => tip,
            None => &tip.as_ref().map_err(|e| e.message.clone())?.sha,
        };
        if codeflow_core::workgraph::claim_base::head_contains(root, head, tip)? {
            return Ok(None);
        }
        Ok(Some((
            format!("head does not contain target '{target}' at {tip}"),
            tip.clone(),
        )))
    })();
    let (message, remedy) = match result {
        Ok(None) => return,
        Ok(Some((message, tip))) => (
            message,
            codeflow_core::remedy::WORK_TARGET_TIP.with(&[("tip", &tip)]),
        ),
        Err(error) => (
            format!("target '{target}' tip is unverified: {error}"),
            codeflow_core::remedy::WORK_TARGET_UNVERIFIED.remedy(),
        ),
    };
    tagged.push(TaggedViolation {
        sha: None,
        violation: Violation::new("work.target_tip", PolicyLevel::Warn, message, remedy),
    });
}

impl NoTarget {
    /// A Git or advertisement read that failed.
    fn read(error: String) -> Self {
        Self {
            message: error,
            remedy: "repair the Git read the message names, then retry".into(),
        }
    }
}

/// The resolved target for the line proof, using the repository default
/// when no explicit, declared, named or unique inferred target exists.
fn line_target(root: &Path, into: Option<&str>) -> Result<String, String> {
    if let Some(target) = into {
        return Ok(target.to_string());
    }
    Ok(codeflow_core::workgraph::default_work_target(root)
        .map_err(|error| error.to_string())?
        .unwrap_or_else(|| "main".to_string()))
}

/// Whether the range is a verified epic integration line (SPC-013 R-60): the
/// same proof classification and the acceptance step use, so the record
/// judge treats each landing on the line as its own change. Any other range
/// is judged whole.
fn verified_epic_line(
    root: &Path,
    branch: &str,
    base_candidates: &[String],
    head: &str,
    target: &str,
) -> Result<bool, String> {
    let Some(suffix) = branch.strip_prefix("integration/") else {
        return Ok(false);
    };
    let digits = suffix.strip_prefix("EPC-").map_or(0, |rest| {
        rest.chars().take_while(char::is_ascii_digit).count()
    });
    let epic_id = suffix.get(..4 + digits).unwrap_or_default();
    // This is the same reader-free name grammar as check_epic_line. Generic
    // integration branches never claim an epic proof and need no repository read.
    if digits == 0
        || !codeflow_core::workgraph::is_valid_epic_format_id(epic_id)
        || !suffix[epic_id.len()..].starts_with('-')
    {
        return Ok(false);
    }
    let sha = resolve_base(root, base_candidates)?
        .ok_or_else(|| format!("cannot prove epic line {branch}: no base revision resolves"))?;
    codeflow_core::workgraph::work_start::epic_line_proof(root, branch, target, &sha, head)
        .map(|proof| {
            matches!(
                proof,
                codeflow_core::workgraph::work_start::EpicLineProof::Verified(..)
            )
        })
        .map_err(|error| format!("cannot prove epic line {branch}: {error}"))
}

/// Name every invalid policy key and, when a key is unknown to this binary,
/// the two-step upgrade order (SPC-013 R-113).
fn report_invalid_policy(errors: &[policy_schema::PolicyError]) {
    for e in errors {
        eprintln!("codeflow ci: policy error: {e}", e = crate::cmd::shown(&e));
    }
    eprintln!(
        "codeflow ci: error: .codeflow/policy.json is invalid — nothing was verified (see `codeflow policy explain`)"
    );
    if let Some(hint) = policy_schema::upgrade_order_hint(errors, env!("CARGO_PKG_VERSION")) {
        eprintln!("codeflow ci: {hint}");
    }
}

fn evaluate_pr_checks(
    git: &GitPolicy,
    body: &str,
    class: ChangeClass,
    breaking_commit: bool,
    protected: bool,
) -> Vec<TaggedViolation> {
    let mut findings = Vec::new();
    if !pr_body::has_content(body) && git.pr_sections.is_active() {
        findings.push(Violation::new(
            "git.pr_sections",
            git.pr_sections,
            "PR body is missing or empty".into(),
            codeflow_core::remedy::PR_BODY_MISSING.remedy(),
        ));
    }
    findings.extend(evaluate_pr_body(git, body));
    let required = release_required(protected, breaking_commit);
    findings.extend(evaluate_pr_structure(git, body, class, required));
    findings.extend(pr_body::presentation(git, body, protected));
    findings.extend(pr_body::summary_shape(git, body));
    if required || find_section(body, &pr_body::release_heading(git)) != SectionState::Missing {
        findings.extend(pr_body::release(git, body, breaking_commit));
    }
    findings
        .into_iter()
        .map(|violation| TaggedViolation {
            sha: None,
            violation,
        })
        .collect()
}

fn breaking_marker(message: &str) -> bool {
    message.lines().next().is_some_and(|subject| {
        subject
            .split_once(": ")
            .is_some_and(|(prefix, _)| prefix.ends_with('!'))
    }) || message
        .lines()
        .skip(1)
        .any(|line| line.starts_with("BREAKING CHANGE:") || line.starts_with("BREAKING-CHANGE:"))
}

fn is_pr_event(env: impl Fn(&str) -> Option<String>) -> bool {
    env("GITHUB_EVENT_NAME")
        .is_some_and(|value| matches!(value.as_str(), "pull_request" | "pull_request_target"))
        || ["CI_MERGE_REQUEST_IID", "BITBUCKET_PR_ID", "GITHUB_HEAD_REF"]
            .iter()
            .any(|key| env(key).is_some_and(|value| !value.is_empty()))
        || env("CI_PIPELINE_SOURCE").as_deref() == Some("merge_request_event")
}

fn protected_base(root: &Path, git: &GitPolicy, base: &str) -> Result<bool, String> {
    if let Some(name) = base.strip_prefix("refs/heads/") {
        return Ok(git.branch_is_protected(name));
    }
    let remote = if let Some(name) = base.strip_prefix("refs/remotes/") {
        Some(name)
    } else {
        let out = codeflow_core::workgraph::history::command()
            .arg("-C")
            .arg(root)
            .args(["show-ref", "--verify", "--quiet"])
            .arg(format!("refs/remotes/{base}"))
            .output()
            .map_err(|error| format!("cannot determine protection of base {base}: {error}"))?;
        match out.status.code() {
            Some(0) => Some(base),
            Some(1) => None,
            _ => {
                return Err(format!(
                    "cannot determine protection of base {base}: Git exited {}",
                    out.status
                ));
            }
        }
    };
    let name = remote
        .and_then(|name| name.split_once('/').map(|(_, branch)| branch))
        .unwrap_or(base);
    Ok(git.branch_is_protected(name))
}

fn release_required(protected: bool, breaking: bool) -> bool {
    protected || breaking
}

#[allow(clippy::too_many_arguments)]
fn evaluate_enumerated_commits(
    root: &Path,
    base_sha: String,
    head: &str,
    range_source: &str,
    git: &codeflow_core::hooks::policy::GitPolicy,
    commits: &[CommitRecord],
    started: Instant,
    deadline: Instant,
) -> CommitRangeEvaluation {
    let total = commits.len();
    let merges = commits.iter().filter(|c| c.is_merge).count();
    println!(
        "codeflow ci: range {}..{} ({}) — {} non-merge commit(s), {} merge(s)",
        short(&base_sha),
        head,
        range_source,
        total - merges,
        merges
    );
    let _ = COMPARED_RANGE.set(format!(
        "base {} with head {}, {total} commit(s)",
        short(&base_sha),
        short(head)
    ));
    let mut violations = Vec::new();
    for (idx, commit) in commits.iter().enumerate() {
        if Instant::now() >= deadline {
            return CommitRangeEvaluation {
                base_sha: Some(base_sha),
                violations,
                ran: false,
                added_lines_ran: git.policy_characters.is_active().then_some(false),
                breaking_commit: false,
                timed_out: Some((idx, total, started.elapsed())),
            };
        }
        violations.extend(evaluate_commits(git, std::slice::from_ref(commit)));
    }
    if Instant::now() >= deadline {
        return CommitRangeEvaluation {
            base_sha: Some(base_sha),
            violations,
            ran: false,
            added_lines_ran: git.policy_characters.is_active().then_some(false),
            breaking_commit: false,
            timed_out: Some((total, total, started.elapsed())),
        };
    }
    let added_lines_ran =
        if git.policy_characters.is_active() {
            match added_lines(root, &base_sha, head) {
                Ok(lines) => {
                    violations.extend(evaluate_added_lines(git, &lines).into_iter().map(
                        |violation| TaggedViolation {
                            sha: None,
                            violation,
                        },
                    ));
                    Some(true)
                }
                Err(error) => {
                    let finding = codeflow_core::remedy::Finding::new(
                        format!("could not diff the range ({error}); added-lines check skipped"),
                        codeflow_core::remedy::CI_RANGE_UNREADABLE.remedy(),
                    );
                    eprintln!("{}", finding.line("codeflow ci", "warning"));
                    Some(false)
                }
            }
        } else {
            None
        };
    CommitRangeEvaluation {
        base_sha: Some(base_sha),
        violations,
        ran: true,
        breaking_commit: commits
            .iter()
            .any(|commit| breaking_marker(&commit.message)),
        added_lines_ran,
        timed_out: None,
    }
}

fn evaluate_commit_range(
    root: &Path,
    base_candidates: &[String],
    head: &str,
    range_source: &str,
    git: &codeflow_core::hooks::policy::GitPolicy,
    step_timeout: Duration,
) -> CommitRangeEvaluation {
    let started = Instant::now();
    let deadline = started.checked_add(step_timeout).unwrap_or(started);
    let base_sha = match resolve_base(root, base_candidates) {
        Ok(value) => value,
        Err(error) => {
            return CommitRangeEvaluation {
                base_sha: None,
                violations: vec![TaggedViolation {
                    sha: None,
                    violation: tracking_state_violation(error),
                }],
                ran: false,
                added_lines_ran: git.policy_characters.is_active().then_some(false),
                breaking_commit: false,
                timed_out: None,
            };
        }
    };
    let Some(base_sha) = base_sha else {
        let tried = base_candidates.join(", ");
        let finding = match base_refusal(root, base_candidates) {
            Some(cause) => codeflow_core::remedy::Finding::new(
                format!(
                    "could not resolve a base ref (tried: {tried}): git refused it: {cause}; commit checks skipped"
                ),
                codeflow_core::remedy::CI_BASE_REFUSED.remedy(),
            ),
            None => codeflow_core::remedy::Finding::new(
                format!("could not resolve a base ref (tried: {tried}); commit checks skipped"),
                codeflow_core::remedy::CI_BASE_UNRESOLVED.remedy(),
            ),
        };
        eprintln!("{}", finding.line("codeflow ci", "warning"));
        return CommitRangeEvaluation {
            base_sha: None,
            violations: Vec::new(),
            ran: false,
            added_lines_ran: git.policy_characters.is_active().then_some(false),
            breaking_commit: false,
            timed_out: None,
        };
    };
    match enumerate_commits(root, &base_sha, head) {
        Ok(commits) => evaluate_enumerated_commits(
            root,
            base_sha,
            head,
            range_source,
            git,
            &commits,
            started,
            deadline,
        ),
        Err(error) => {
            let finding = codeflow_core::remedy::Finding::new(
                format!("could not enumerate commits ({error}); commit checks skipped"),
                codeflow_core::remedy::CI_RANGE_UNREADABLE.remedy(),
            );
            eprintln!("{}", finding.line("codeflow ci", "warning"));
            CommitRangeEvaluation {
                base_sha: None,
                violations: Vec::new(),
                ran: false,
                added_lines_ran: git.policy_characters.is_active().then_some(false),
                breaking_commit: false,
                timed_out: None,
            }
        }
    }
}

/// An unreadable tracking state always blocks, independently of policy levels.
pub(super) fn tracking_state_violation(error: impl std::fmt::Display) -> Violation {
    Violation::always_blocking(
        "work.tracking_state",
        codeflow_core::workgraph::work_start::tracking_state_message(error),
        "repair CodeFlow state or task-home access before task work",
    )
}

/// These variants include repository reads and record decoding/parsing. Their
/// failure cannot establish that tracking state satisfies the configured rules.
fn work_start_reader_error(error: &codeflow_core::workgraph::work_start::WorkStartError) -> bool {
    use codeflow_core::workgraph::work_start::WorkStartError;
    matches!(
        error,
        WorkStartError::Repository(_) | WorkStartError::InvalidGraph(_)
    )
}

/// A work branch carrying a task id (any sanctioned prefix) may contain
/// implementation only after its planning record is present on the
/// declared integration target: the same read-only merge-base preflight as
/// `codeflow work start`.
/// Returns whether the branch's task was checked, so the caller runs the
/// visible-workgraph check for it.
#[allow(clippy::too_many_arguments)] // The run context and its validated exemption class.
fn own_branch_preflight(
    root: &Path,
    branch: &str,
    head: &str,
    stacked: &[ReviewedPin],
    level: PolicyLevel,
    exemption: bool,
    tagged: &mut Vec<TaggedViolation>,
    ran: &mut Vec<&str>,
) -> bool {
    let claims = match branch_claims_task_id(root, branch) {
        Ok(claims) => claims,
        Err(error) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation: tracking_state_violation(error),
            });
            return false;
        }
    };
    if branch.starts_with("task/") || claims {
        match durable_work_tracking_enabled(root) {
            Ok(true) => {
                evaluate_work_start(root, branch, head, stacked, level, exemption, tagged);
                ran.push("work-start");
                return true;
            }
            Ok(false) => {}
            Err(error) => {
                tagged.push(TaggedViolation {
                    sha: None,
                    violation: tracking_state_violation(error),
                });
                ran.push("work-start");
            }
        }
    }
    false
}

/// The visible workgraph, checked once per run for tracked work at the
/// `git.work_planning` level (TSK-133).
fn visible_graph_check(
    root: &Path,
    level: PolicyLevel,
    tagged: &mut Vec<TaggedViolation>,
    ran: &mut Vec<&str>,
) {
    // The one docs validation of a run (TSK-451), named once in `ran` and
    // in the output.
    ran.push("work.valid_graph");
    println!("codeflow ci: work.valid_graph: the docs validation of this run");
    let workgraph = validate_workgraph(root);
    if !workgraph.is_clean() {
        let findings = workgraph
            .issues
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("; ");
        tagged.push(TaggedViolation {
            sha: None,
            violation: Violation::new(
                "work.valid_graph",
                level,
                format!("visible durable workgraph is invalid: {findings}"),
                codeflow_core::remedy::WORKGRAPH_INVALID.remedy(),
            ),
        });
    }
}

/// The reviewed predecessor heads a pushed task branch stacks on (SPC-013
/// R-42, issue #69): `work claim --on` creates such a branch at a reviewed
/// pin, and every later push of it contains that pin. Each is honoured only
/// as the claim honoured it, through the same review lookup, so a branch
/// tip or another movable ref never stands in for review. A candidate that
/// is not honoured is noted and the ordinary checks judge the range.
fn stacked_pins(root: &Path, git: &GitPolicy, branch: &str, head: &str) -> Vec<ReviewedPin> {
    // A read that fails honours no pin, the strict side; the work-start
    // check reads the same task and target and reports the failure. The
    // task and its target come from the judged head under the run's
    // policy, never the checkout, since an honoured pin changes how the
    // criteria are judged (TSK-350 AC-2).
    let Ok(Some(task_id)) =
        codeflow_core::workgraph::judged_task_id(root, &git.branch_prefixes, branch, head)
    else {
        return Vec::new();
    };
    let Ok(declared) = codeflow_core::workgraph::task_target_at_revision(root, &task_id, head)
    else {
        return Vec::new();
    };
    let Ok(Some(target)) = resolve_work_target_checked(root, declared.as_deref()) else {
        return Vec::new();
    };
    match codeflow_core::workgraph::work_start::stacked_pins(
        root,
        &task_id,
        &target.target,
        head,
        &|branch, sha, covers| super::work::review_lookup(root, branch, sha, covers),
    ) {
        Ok(pins) => {
            for pin in &pins {
                println!(
                    "codeflow ci: {task_id} stacks on {}'s reviewed head {}; the commits up to it are judged as that pull request",
                    pin.task_id(),
                    pin.revision()
                );
            }
            pins
        }
        Err(error) => {
            let finding = codeflow_core::remedy::Finding::new(
                format!("a predecessor head in this range is not honoured as reviewed: {error}"),
                codeflow_core::remedy::WORK_START_MERGE_PLANNING
                    .with(&[("target", &target.target), ("id", &task_id)]),
            );
            println!("{}", finding.line("codeflow ci", "note"));
            Vec::new()
        }
    }
}

/// The task checks for the task the branch carries, at the
/// `git.work_planning` level (TSK-133).
pub(super) fn branch_task_at(
    root: &Path,
    branch: &str,
    head: &str,
) -> Result<Option<String>, String> {
    match task_id_from_branch_at(root, branch, head).map_err(|error| error.to_string())? {
        Some(task) => Ok(Some(task)),
        None => task_id_from_branch(root, branch).map_err(|error| error.to_string()),
    }
}

pub(super) fn work_target_at(
    root: &Path,
    branch: &str,
    head: &str,
    task: &str,
) -> Result<Option<String>, String> {
    match declared_work_target_at_revision(root, branch, head).map_err(|error| error.to_string())? {
        Some(target) => Ok(Some(target)),
        None => declared_work_target(root, task).map_err(|error| error.to_string()),
    }
}

fn evaluate_work_start(
    root: &Path,
    branch: &str,
    head: &str,
    stacked: &[ReviewedPin],
    level: PolicyLevel,
    exemption: bool,
    tagged: &mut Vec<TaggedViolation>,
) {
    // The head's records first: from a base checkout (the hosted policy
    // workflow) the branch's own standalone record is not on disk.
    let task_at_head = match branch_task_at(root, branch, head) {
        Ok(task) => task,
        Err(error) => {
            tagged.push(TaggedViolation {
                sha: None,
                violation: tracking_state_violation(error),
            });
            return;
        }
    };
    if let Some(task_id) = task_at_head {
        let declared = match work_target_at(root, branch, head, &task_id) {
            Ok(target) => target,
            Err(error) => {
                tagged.push(TaggedViolation {
                    sha: None,
                    violation: tracking_state_violation(error),
                });
                return;
            }
        };
        let target = match resolve_work_target_checked(root, declared.as_deref()) {
            Ok(resolved) => resolved.map_or_else(|| "main".to_string(), |r| r.target),
            Err(error) => {
                tagged.push(TaggedViolation {
                    sha: None,
                    violation: if work_start_reader_error(&error) {
                        tracking_state_violation(error)
                    } else {
                        Violation::new(
                            "work.stable_planning_anchor",
                            level,
                            error.to_string(),
                            codeflow_core::remedy::WORK_START_RECONCILE.with(&[("id", &task_id)]),
                        )
                    },
                });
                return;
            }
        };
        let admission = if exemption {
            codeflow_core::workgraph::work_start::check_secret_scan_exemption_admission(
                root, &task_id, &target, branch, head,
            )
        } else {
            codeflow_core::workgraph::work_start::check_work_admission_on(
                root, &task_id, &target, branch, head, stacked,
            )
        };
        if let Err(error) = admission {
            tagged.push(TaggedViolation {
                sha: None,
                violation: if work_start_reader_error(&error) {
                    tracking_state_violation(error)
                } else {
                    Violation::new(
                        "work.stable_planning_anchor",
                        level,
                        error.to_string(),
                        error.admission_remedy(&target, &task_id),
                    )
                },
            });
        }
    } else {
        tagged.push(TaggedViolation {
            sha: None,
            violation: Violation::new(
                "work.task_record",
                level,
                format!("task branch '{branch}' does not identify a visible task record"),
                codeflow_core::remedy::TASK_RECORD_MISSING.remedy(),
            ),
        });
    }
}

/// Whether `--commits-from` names a commit other than the resolved base,
/// so the commit checks run over a range the other checks do not. A
/// `--commits-from` that does not resolve differs from any base.
fn split_range(
    root: &Path,
    commits_from: Option<&str>,
    base: Option<&str>,
) -> Result<bool, String> {
    Ok(match commits_from {
        Some(from) => rev_parse(root, from)?.as_deref() != base,
        None => false,
    })
}

/// The strength of a security level as the managed security review reads
/// it; anything else ranks below `off`, since that job refuses it.
fn security_rank(level: &str) -> u8 {
    match level {
        "block" => 3,
        "warn" => 2,
        "off" => 1,
        _ => 0,
    }
}

/// sathyassn/codeflow#81: name a change that lowers or removes
/// `git.security_review` or `git.dep_audit`, so its reviewer sees it. The
/// managed security review keeps reading the target's levels, so the lower
/// level applies only once the change lands.
fn note_lowered_security_levels(
    root: &Path,
    judging: &Result<Option<serde_json::Value>, String>,
    head: &str,
) {
    for line in security_level_notes(root, judging, head) {
        println!("{line}");
    }
}

/// The notes [`note_lowered_security_levels`] prints.
fn security_level_notes(
    root: &Path,
    judging: &Result<Option<serde_json::Value>, String>,
    head: &str,
) -> Vec<String> {
    let mut notes = Vec::new();
    let Ok(Some(base)) = judging else {
        return notes;
    };
    // A head without the policy file removes every key it held; one that
    // cannot be read or parsed leaves each key's change unknown, which is
    // named too, never passed over.
    let head_raw = match codeflow_core::hooks::landed_policy::policy_text_at(root, head) {
        Ok(Some(text)) => serde_json::from_str::<serde_json::Value>(&text)
            .map(Some)
            .map_err(|error| format!("does not parse ({error})")),
        Ok(None) => Ok(None),
        Err(error) => Err(format!("cannot be read ({error})")),
    };
    for key in ["security_review", "dep_audit"] {
        let pointer = format!("/git/{key}");
        let Some(was) = base.pointer(&pointer).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let text = match &head_raw {
            Err(why) => format!(
                "whether this change lowers git.{key} ({was} on the target) cannot be told: the head's .codeflow/policy.json {why}"
            ),
            Ok(head_raw) => {
                let now = head_raw
                    .as_ref()
                    .and_then(|raw| raw.pointer(&pointer))
                    .and_then(serde_json::Value::as_str);
                match now {
                    None => format!(
                        "this change removes git.{key} (it is {was} on the target); the security review fails closed without it once the change lands"
                    ),
                    Some(now) if security_rank(now) < security_rank(was) => format!(
                        "this change lowers git.{key} from {was} to {now}; the security review keeps the target's {was} until the change lands"
                    ),
                    Some(_) => continue,
                }
            }
        };
        let finding = codeflow_core::remedy::Finding::new(
            text,
            codeflow_core::remedy::CI_SECURITY_LEVEL_LOWERED.with(&[("key", key), ("was", was)]),
        );
        notes.push(finding.line("codeflow ci", "note"));
    }
    notes
}

/// The blob id of `path` at `rev`, or `None` when the commit lacks it; a
/// tree that cannot be read is the error ([`codeflow_core::git::blob_id_at`]).
fn blob_at(root: &Path, rev: &str, path: &str) -> Result<Option<String>, String> {
    codeflow_core::git::blob_id_at(root, rev, path)
}

/// sathyassn/codeflow#81: name a change that adds, edits or removes the
/// project setup hook. The hook runs in the gates job with the gate's
/// authority, as the CI file does, so its reviewer is the boundary.
fn note_changed_setup_hook(root: &Path, base: &str, head: &str) {
    if let Some(line) = setup_hook_note(root, base, head) {
        println!("{line}");
    }
}

/// The note [`note_changed_setup_hook`] prints, if any.
fn setup_hook_note(root: &Path, base: &str, head: &str) -> Option<String> {
    const HOOK: &str = ".codeflow/ci-setup.sh";
    let (was, now) = match (blob_at(root, base, HOOK), blob_at(root, head, HOOK)) {
        (Ok(was), Ok(now)) => (was, now),
        (Err(error), _) | (_, Err(error)) => {
            let finding = codeflow_core::remedy::Finding::new(
                format!("whether this change edits {HOOK}, which runs in the gates job before `codeflow test`, cannot be told: {error}"),
                codeflow_core::remedy::CI_SETUP_HOOK_CHANGED.remedy(),
            );
            return Some(finding.line("codeflow ci", "note"));
        }
    };
    let verb = match (&was, &now) {
        (None, Some(_)) => "adds",
        (Some(_), None) => "removes",
        (Some(a), Some(b)) if a != b => "edits",
        _ => return None,
    };
    let finding = codeflow_core::remedy::Finding::new(
        format!("this change {verb} {HOOK}, which runs in the gates job before `codeflow test` with the gate's authority; review it as you would the CI file"),
        codeflow_core::remedy::CI_SETUP_HOOK_CHANGED.remedy(),
    );
    Some(finding.line("codeflow ci", "note"))
}

/// Report the policy source. Loading refuses malformed or unreadable policy;
/// those cases can appear here only if the file changes after loading.
fn print_source_banner(root: &Path) {
    match Policy::source(root) {
        PolicySource::UnreadableFile(error) => {
            println!(
                "codeflow ci: cannot read policy: {}",
                codeflow_core::git::display_message(&error)
            );
        }
        PolicySource::ProjectFile => {
            println!("codeflow ci: verifying against .codeflow/policy.json");
        }
        PolicySource::MalformedFile => {
            println!("codeflow ci: .codeflow/policy.json became malformed after loading");
        }
        PolicySource::Absent => println!(
            "codeflow ci: no .codeflow/policy.json — verifying against built-in charter defaults"
        ),
    }
}

/// Print every violation and an honest summary naming what ran vs what was
/// skipped; return the process exit code: 1 when any violation blocks, 2 when
/// the commit checks or the added-lines check were skipped (the range was not
/// verified in full, which is not a pass), else 0. A skipped branch-naming
/// check is reported but not fatal: a detached-head run without a CI branch
/// variable is a legitimate state.
fn report(tagged: &[TaggedViolation], ran: &[&str], skipped: &[&str]) -> i32 {
    for t in tagged {
        let plane = match &t.sha {
            Some(sha) => format!("ci commit {}", short(sha)),
            None => "ci".to_string(),
        };
        if t.violation.rule == workflow_change::RULE {
            eprintln!("{}", workflow_change::render(&t.violation, &plane));
        } else if t.violation.rule.starts_with("work.") {
            eprintln!(
                "{}",
                t.violation.render_invariant(
                    &plane,
                    ".codeflow/project.toml full tier or an existing durable task layout"
                )
            );
        } else {
            eprintln!("{}", t.violation.render(&plane));
        }
    }

    let violations: Vec<Violation> = tagged.iter().map(|t| t.violation.clone()).collect();
    let blocking = any_blocking(&violations);
    let warnings = violations
        .iter()
        .filter(|v| v.level == PolicyLevel::Warn)
        .count();
    let blocks = violations
        .iter()
        .filter(|v| v.level == PolicyLevel::Block)
        .count();

    if violations.is_empty() {
        if skipped.is_empty() {
            let mut line = codeflow_core::terminal::Line::new();
            line.text("codeflow ci: ");
            line.token(
                &codeflow_core::terminal::Sign::Approved
                    .with_word("Passed", codeflow_core::terminal::stdout_style()),
            );
            line.text(&format!(": {} check(s) passed", ran.join(", ")));
            println_line!(line);
        } else {
            let ran_desc = if ran.is_empty() {
                "none".to_string()
            } else {
                ran.join(", ")
            };
            let mut line = codeflow_core::terminal::Line::new();
            line.text("codeflow ci: ");
            line.token(
                &codeflow_core::terminal::Sign::NeedsYou
                    .with_word("Warning", codeflow_core::terminal::stderr_style()),
            );
            line.text(&format!(
                ": no violations in the checks that ran ({ran_desc}); skipped: {}",
                skipped.join(", ")
            ));
            eprintln_line!(line);
        }
    } else if blocking {
        let mut line = codeflow_core::terminal::Line::new();
        line.text("codeflow ci: ");
        line.token(
            &codeflow_core::terminal::Sign::Failed.token(codeflow_core::terminal::stderr_style()),
        );
        line.text(&format!(": {blocks} blocking, {warnings} warning(s)"));
        eprintln_line!(line);
    } else if skipped.is_empty() {
        let mut line = codeflow_core::terminal::Line::new();
        line.text("codeflow ci: ");
        line.token(
            &codeflow_core::terminal::Sign::NeedsYou
                .with_word("Warning", codeflow_core::terminal::stderr_style()),
        );
        line.text(&format!(
            ": {warnings} warning(s) only; proceeding (checks run: {})",
            ran.join(", ")
        ));
        eprintln_line!(line);
    } else {
        let mut line = codeflow_core::terminal::Line::new();
        line.text("codeflow ci: ");
        line.token(
            &codeflow_core::terminal::Sign::NeedsYou
                .with_word("Warning", codeflow_core::terminal::stderr_style()),
        );
        line.text(&format!(
            ": {warnings} warning(s); skipped: {}",
            skipped.join(", ")
        ));
        eprintln_line!(line);
    }

    if blocking {
        1
    } else if skipped.contains(&"commit") || skipped.contains(&"added-lines") {
        2
    } else {
        0
    }
}

// ---------------------------------------------------------------------------
// pure evaluators (git-free, env-free — unit-tested directly)
// ---------------------------------------------------------------------------

/// Run every commit through the same `git_hook::commit_msg` the commit-msg
/// hook runs (format, breaking-footer, AI attribution, emoji), tagging each
/// finding with its commit sha. Reusing that function is what guarantees the
/// CI checks cannot drift from the hook (ADR-0017). History is committed
/// content, so the policy-character rule scans each stored message whole,
/// merges included (ADR-0067 names no merge exemption).
fn evaluate_commits(git: &GitPolicy, commits: &[CommitRecord]) -> Vec<TaggedViolation> {
    let mut out = Vec::new();
    for c in commits {
        let violations = if c.is_merge {
            git_hook::policy_characters_in_message(
                git,
                &c.message,
                &git_hook::MessageSource::Committed,
            )
            .into_iter()
            .collect()
        } else {
            git_hook::commit_msg_with_files(
                git,
                &c.message,
                &c.files,
                false,
                &git_hook::MessageSource::CommittedSha(c.sha.clone()),
            )
            .violations
        };
        for violation in violations {
            out.push(TaggedViolation {
                sha: Some(c.sha.clone()),
                violation,
            });
        }
    }
    out
}

/// Check the head branch name against the naming policy. Mirrors the pre-push
/// hook's condition exactly (protected branches are exempt — governed by the
/// protection rules, not naming).
fn evaluate_branch(git: &GitPolicy, branch: &str) -> Option<TaggedViolation> {
    if branch.is_empty()
        || git.branch_is_protected(branch)
        || !git.branch_naming.is_active()
        || git.branch_name_ok(branch)
    {
        return None;
    }
    Some(TaggedViolation {
        sha: None,
        violation: Violation::new(
            "git.branch_naming",
            git.branch_naming,
            format!("branch '{branch}' does not match `{{prefix}}/{{kebab-name}}`"),
            codeflow_core::remedy::BRANCH_NAME
                .with(&[("prefixes", &git.branch_prefixes.join(" "))]),
        ),
    })
}

/// Scan a PR/MR body for AI attribution, emoji and policy characters with the
/// same public `standards` functions the git-guard's PR-body scan uses
/// (identical rules, so the two planes flag identical content).
fn evaluate_pr_body(git: &GitPolicy, body: &str) -> Vec<Violation> {
    let mut out = Vec::new();
    if git.ai_attribution.is_active() {
        if let Some(which) = standards::find_attribution(body) {
            out.push(Violation::new(
                "git.ai_attribution",
                git.ai_attribution,
                format!("PR body contains AI attribution ({which})"),
                codeflow_core::remedy::PR_AI_ATTRIBUTION.remedy(),
            ));
        }
    }
    if git.commit_emoji.is_active() && standards::find_emoji(body).is_some() {
        out.push(Violation::new(
            "git.commit_emoji",
            git.commit_emoji,
            "PR body contains an emoji".to_string(),
            codeflow_core::remedy::PR_EMOJI.remedy(),
        ));
    }
    out.extend(standards::pr_body_policy_character(git, body));
    if codeflow_core::validate::docs::ledger_citation(body).is_some() {
        out.push(Violation::always_blocking(
            "coord.ledger_citation",
            "PR body cites a coordination ledger id (an FU, LN or WS id)".to_string(),
            &codeflow_core::remedy::COORD_LEDGER_CITATION.remedy(),
        ));
    }
    out
}

/// The policy-character rule over the lines a range adds (ADR-0067): one
/// finding per added line under a [`standards::POLICY_CHARACTER_TREES`] entry
/// that carries an en or em dash, naming the file and line. Only added lines
/// are judged, so existing bytes are grandfathered and nothing asks for a
/// sweep or a rewrite of `docs/decisions/` history.
fn evaluate_added_lines(git: &GitPolicy, lines: &[AddedLine]) -> Vec<Violation> {
    if !git.policy_characters.is_active() {
        return Vec::new();
    }
    lines
        .iter()
        .filter(|added| standards::in_policy_character_tree(&added.path))
        .filter_map(|added| {
            let (_, c) = standards::find_policy_character(&added.text)?;
            // The path is a storage key; a person sees its exact escaped name.
            let shown = codeflow_core::git::display_key(&added.path);
            Some(Violation::new(
                "git.policy_characters",
                git.policy_characters,
                format!(
                    "{shown}:{} adds an {}",
                    added.line,
                    standards::policy_character_name(c)
                ),
                codeflow_core::remedy::FILE_POLICY_CHARACTER.with(&[("path", &shown)]),
            ))
        })
        .collect()
}

/// How a required PR-body section was (or was not) found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionState {
    /// A matching heading exists with real content under it.
    Present,
    /// A matching heading exists but carries no content — only HTML comments,
    /// blank lines, and bare `-` bullets before the next heading.
    Empty,
    /// No matching heading at all.
    Missing,
    /// More than one matching document heading makes the declaration ambiguous.
    Duplicate,
}

/// Enforce the PR-body structure policy (`git.pr_sections`), scaled to the
/// change class (TSK-135, see [`change_class`]). A code range needs the
/// `pr_required_sections` headings plus the `pr_code_sections` ones; a
/// docs-only range skips the code sections; a light range needs only
/// Summary and Changes, under their mapped headings and only where the
/// project still requires them. Template remnants (leftover placeholders
/// from the shipped PR template) draw a WARN, never a block, whatever the
/// level says.
fn evaluate_pr_structure(
    git: &GitPolicy,
    body: &str,
    class: ChangeClass,
    release_required: bool,
) -> Vec<Violation> {
    if !git.pr_sections.is_active() {
        return Vec::new();
    }
    let mut out = Vec::new();

    // (section, why it is required) — code sections carry the reason so the
    // finding explains itself; dedupe so a heading in both lists reports once.
    let light = class.light;
    let release_headings = adoption::mapped_sections(git, &["Release impact".into()]);
    let light_sections = adoption::mapped_sections(git, &LIGHT_SECTIONS.map(String::from));
    let mut required: Vec<(&str, &str)> = git
        .pr_required_sections
        .iter()
        .filter(|s| {
            if release_headings.iter().any(|r| r.eq_ignore_ascii_case(s)) {
                release_required
            } else {
                !light || light_sections.iter().any(|l| l.eq_ignore_ascii_case(s))
            }
        })
        .map(|s| (s.as_str(), ""))
        .collect();
    if !class.docs_only {
        for s in &git.pr_code_sections {
            if !release_required && release_headings.iter().any(|r| r.eq_ignore_ascii_case(s)) {
                continue;
            }
            if !required
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(s))
            {
                required.push((s.as_str(), " (the range touches code)"));
            }
        }
    }

    for (section, why) in required {
        let (found, detail) = match find_section(body, section) {
            SectionState::Present => continue,
            SectionState::Duplicate => (
                format!("PR body has duplicate section '## {section}'{why}"),
                &codeflow_core::remedy::PR_SECTION_DUPLICATE,
            ),
            SectionState::Empty => (
                format!("PR body section '## {section}' is present but empty{why}"),
                &codeflow_core::remedy::PR_SECTION_EMPTY,
            ),
            SectionState::Missing => (
                format!("PR body is missing required section '## {section}'{why}"),
                &codeflow_core::remedy::PR_SECTION_MISSING,
            ),
        };
        out.push(Violation::new(
            "git.pr_sections",
            git.pr_sections,
            found,
            detail.remedy(),
        ));
    }

    // Template remnants: always warn-only — a nudge to finish the body, never
    // a block (mirrors the breaking_watch_paths tripwire convention).
    for (line_no, what) in find_placeholders(&strip_html_comments(body, true)) {
        out.push(Violation::new(
            "git.pr_sections",
            PolicyLevel::Warn,
            format!("PR body line {line_no} is a template remnant ({what})"),
            codeflow_core::remedy::PR_TEMPLATE_REMNANT.remedy(),
        ));
    }
    out
}

/// The only sections a light range's PR body needs (TSK-135 AC-1).
const LIGHT_SECTIONS: [&str; 2] = ["Summary", "Changes"];

/// Whether one changed path counts as documentation for the docs-only class:
/// recognized prose, inert documentation images, license text, or GitHub
/// issue forms. A docs directory alone does not make executable content
/// documentation.
/// Everything unrecognized — code, config, CI yml, `Cargo.*`, `src/` — is a
/// code change; in particular `.github/workflows/**` is CI config, not docs.
fn is_docs_path(path: &str) -> bool {
    // The path is an exact name (OS text rule, issue 79): trimming it would
    // let `README.md` plus a carriage return borrow the `md` exemption.
    let p = path;
    let name = p.rsplit('/').next().unwrap_or(p);
    // Instructions and shipped assets can change runtime/agent behavior even
    // when their serialization is Markdown. Prefer extra evidence to a prose
    // exemption for these contract surfaces.
    if matches!(name, "AGENTS.md" | "CLAUDE.md" | "SKILL.md")
        || p.starts_with("assets/")
        || p.split('/').any(|part| {
            matches!(
                part,
                ".agents" | ".claude" | ".codex" | ".grok" | ".codeflow"
            )
        })
    {
        return false;
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.to_ascii_uppercase().starts_with("LICENSE") && extension.is_empty() {
        return true;
    }
    if p.starts_with(".github/ISSUE_TEMPLATE/") && matches!(extension.as_str(), "yml" | "yaml") {
        return true;
    }
    matches!(extension.as_str(), "md" | "txt" | "rst" | "adoc")
        || (p.starts_with("docs/")
            && matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"))
}

/// Remove every `<!-- … -->` span (multi-line included). An unclosed comment
/// swallows the rest of the text — exactly how a markdown renderer treats it.
fn strip_html_comments(text: &str, preserve_lines: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        if preserve_lines {
            let end = rest[start..]
                .find("-->")
                .map_or(rest.len(), |end| start + end + 3);
            out.extend(rest[start..end].chars().filter(|ch| *ch == '\n'));
        }
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Scan the body for leftovers of the shipped PR template, each reported as
/// (1-based line number, what it is): the paste-your-output
/// placeholder, a table row of empty cells (`|  |  |`), and unresolved
/// Release impact alternatives. The line's own text is never returned: the
/// policy run's log carries none of the body (TSK-1040).
fn find_placeholders(body: &str) -> Vec<(usize, &'static str)> {
    let mut out = Vec::new();
    for (idx, line) in body.lines().enumerate() {
        let t = line.trim();
        let normalized = t
            .replace('`', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let what = if t.contains("(paste the real test summary output here)") {
            "the template's paste-your-output placeholder"
        } else if is_empty_table_row(t) {
            "a table row of empty cells"
        } else if normalized.contains("none | patch | minor | major")
            || normalized.contains("yes | no")
            || normalized
                .strip_prefix("- migration:")
                .is_some_and(|value| value.trim() == "none, steps, or \"see breaking change\"")
        {
            "unresolved template alternatives or placeholders"
        } else {
            continue;
        };
        out.push((idx + 1, what));
    }
    out
}

/// A table row whose every cell is whitespace, e.g. `|  |  |` — at least two
/// cells, so a lone `|` or `| |` spacer is not flagged.
fn is_empty_table_row(t: &str) -> bool {
    let Some(inner) = t.strip_prefix('|').and_then(|rest| rest.strip_suffix('|')) else {
        return false;
    };
    let cells: Vec<&str> = inner.split('|').collect();
    cells.len() >= 2 && cells.iter().all(|c| c.trim().is_empty())
}

// ---------------------------------------------------------------------------
// CI-platform range / branch detection (env-injected — unit-tested directly)
// ---------------------------------------------------------------------------

/// Auto-detect the commit range from CI-platform environment variables. The
/// `env` accessor returns non-empty values only. Verified variable names:
/// GitHub `GITHUB_BASE_REF`/`GITHUB_HEAD_REF`; GitLab
/// `CI_MERGE_REQUEST_DIFF_BASE_SHA`/`CI_COMMIT_SHA`; Bitbucket
/// `BITBUCKET_PR_DESTINATION_COMMIT`/`BITBUCKET_COMMIT`. Outside those,
/// `CODEFLOW_DEFAULT_BRANCH` names the base branch explicitly (documented in
/// `assets/base/ci/ci-generic.sh`); the terminal fallback tries the policy's
/// protected branches (`git.protected_branches`, e.g. `main` then `master`).
/// Context resolution inserts a declared target before that final fallback.
fn detect_range<F: Fn(&str) -> Option<String>>(env: F, protected: &[String]) -> DetectedRange {
    // GitLab merge-request pipeline: an exact base sha is provided.
    if let Some(base) = env("CI_MERGE_REQUEST_DIFF_BASE_SHA") {
        let (head, head_source) = detected_head(&env, "CI_COMMIT_SHA");
        return DetectedRange {
            base_candidates: vec![base],
            head,
            head_source,
            source: RangeSource::Platform("GitLab CI_MERGE_REQUEST_DIFF_BASE_SHA"),
        };
    }
    // Bitbucket pull-request pipeline: destination-branch commit hash.
    if let Some(base) = env("BITBUCKET_PR_DESTINATION_COMMIT") {
        let (head, head_source) = detected_head(&env, "BITBUCKET_COMMIT");
        return DetectedRange {
            base_candidates: vec![base],
            head,
            head_source,
            source: RangeSource::Platform("Bitbucket BITBUCKET_PR_DESTINATION_COMMIT"),
        };
    }
    // GitHub Actions pull_request: base is a branch NAME, read by exact ref
    // (see `base_refs`; the remote-tracking ref is present with
    // fetch-depth: 0). Head stays HEAD (the checked-out PR head).
    if let Some(base_ref) =
        env("GITHUB_BASE_REF").and_then(|value| env_branch("GITHUB_BASE_REF", &value))
    {
        return DetectedRange {
            base_candidates: base_refs(&base_ref),
            head: "HEAD".to_string(),
            head_source: "checkout HEAD",
            source: RangeSource::Platform("GitHub GITHUB_BASE_REF"),
        };
    }
    // Explicit escape hatch for hosts with none of the variables above:
    // CODEFLOW_DEFAULT_BRANCH names the base branch, read by exact ref (see
    // `base_refs`).
    if let Some(base) = env("CODEFLOW_DEFAULT_BRANCH")
        .and_then(|value| env_branch("CODEFLOW_DEFAULT_BRANCH", &value))
    {
        return DetectedRange {
            base_candidates: base_refs(&base),
            head: "HEAD".to_string(),
            head_source: "checkout HEAD",
            source: RangeSource::DefaultBranch(base),
        };
    }
    // Terminal fallback: the policy's protected branches — the default branch
    // is virtually always among them, so a master-default repo resolves too.
    // Globs cannot name a ref and are skipped; per branch, its remote-tracking
    // ref then the local branch (the first candidate that resolves wins).
    let mut base_candidates: Vec<String> = Vec::new();
    for b in protected {
        if b.contains(['*', '?', '[']) {
            continue;
        }
        base_candidates.extend(branch_anchors(b));
    }
    if base_candidates.is_empty() {
        base_candidates = branch_anchors("main");
    }
    DetectedRange {
        base_candidates,
        head: "HEAD".to_string(),
        head_source: "checkout HEAD",
        source: RangeSource::ProtectedBranches,
    }
}

/// The branch an environment variable names, or `None`, with a warning,
/// when its value breaks Git's branch-name rules (`main~1`, `main@{0}`,
/// `main `). Such a value is ignored and the next base source is used. The
/// value is the author's or the CI host's input: it is read by exact ref and
/// never rewritten.
fn env_branch(key: &str, value: &str) -> Option<String> {
    if is_branch_name(value) {
        return Some(value.to_string());
    }
    let warning = codeflow_core::remedy::Finding::new(
        format!("{key} '{value}' is not a valid branch name, so it is ignored and the next base source is used"),
        codeflow_core::remedy::CI_BASE_UNRESOLVED.remedy(),
    );
    println!("{}", warning.line("codeflow ci", "warning"));
    None
}

/// Git's branch-name rules, as `git check-ref-format --branch` applies them:
/// no control character, space, `~`, `^`, `:`, `?`, `*`, `[` or `\`; no `..`,
/// `@{` or `//`; not `HEAD`; no leading `-` or `/`, no trailing `/` or `.`;
/// and no path component that starts with `.` or ends with `.lock`. `@`,
/// `release@2026` and a hexadecimal name (`deadbeef`) are valid. Git also
/// accepts `@{-N}` by expanding it to an earlier checkout's branch; a base
/// name is never rewritten, so that form is refused.
fn is_branch_name(name: &str) -> bool {
    !name.is_empty()
        && name != "HEAD"
        && !name.starts_with(['-', '/'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && !name
            .bytes()
            .any(|byte| byte <= b' ' || byte == 0x7f || b"~^:?*[\\".contains(&byte))
        && name
            .split('/')
            .all(|part| !part.starts_with('.') && !part.as_bytes().ends_with(b".lock"))
}

/// The exact refs a base branch named by CI metadata, `CODEFLOW_DEFAULT_BRANCH`
/// or `--into` is read from: a full ref (`refs/...`) as written, so
/// `refs/remotes/upstream/main` reads upstream; `origin/<b>` as
/// `refs/remotes/origin/<b>`; and any other name as [`branch_anchors`].
pub(super) fn base_refs(name: &str) -> Vec<String> {
    if name.starts_with("refs/") {
        vec![name.to_string()]
    } else if let Some(branch) = name.strip_prefix("origin/") {
        vec![format!("refs/remotes/origin/{branch}")]
    } else {
        branch_anchors(name)
    }
}

/// The refs that may anchor a base branch `name`, in order: its
/// remote-tracking ref, then the local branch, each spelled in full. Git
/// resolves a short `origin/main` to `refs/heads/origin/main` before
/// `refs/remotes/origin/main`, and a bare `main` to a tag of that name before
/// the branch, so a short spelling would let an author-made local ref stand
/// in for the protected branch.
pub(super) fn branch_anchors(name: &str) -> Vec<String> {
    vec![
        format!("refs/remotes/origin/{name}"),
        format!("refs/heads/{name}"),
    ]
}

/// The branch names a range is judged under (SPC-013 R-120): its head, the
/// branch a pull request merges into, and the destination that holds them.
pub(super) struct Names<'a> {
    pub branch: &'a str,
    pub into: Option<&'a str>,
    /// `--into` as the caller gave it, `None` when the run inferred its
    /// target; only a given one earns the own-line exception (TSK-350).
    pub into_flag: Option<&'a str>,
    pub destination: Option<&'a str>,
    /// The destination's advertisement, when the caller already asked it.
    pub advertisement: Option<&'a str>,
    /// The candidate authority's tip (`--policy-from`, which the pre-push
    /// hook sets to the destination default branch's tip): beside the base,
    /// a tip whose first-parent line a clean merge after a review may come
    /// from (TSK-220).
    pub candidate: Option<&'a str>,
    /// The timeout and attempts for asking the destination (TSK-1301).
    pub limits: codeflow_core::git::remote_query::QueryLimits,
    /// The hosted run's read token for the destination (TSK-1252).
    pub token: &'a RunToken,
    /// The release scope, asked once per run and shared by the checks.
    release: std::cell::OnceCell<
        Result<
            Option<(
                codeflow_core::workgraph::release_line::Destination,
                codeflow_core::workgraph::release_line::Scope,
            )>,
            acceptance::ScopeError,
        >,
    >,
}

/// The variable that carries the hosted run's read token to `codeflow ci`
/// (TSK-1252). The managed policy workflow sets it on the `codeflow ci`
/// step only, from `github.token`, under `permissions: contents: read`.
pub(super) const TOKEN_ENV: &str = "CODEFLOW_CI_TOKEN";

/// The hosted run's read token for the destination lookup, and whether it
/// is sent (TSK-1252).
pub(super) enum RunToken {
    /// No token was given.
    Absent,
    /// A token was given and is not sent, for the reason held.
    Withheld(String),
    /// A token was given, read but not yet bound to the destination.
    Given(String),
    /// The token, bound to the destination of this run's repository.
    Sent(codeflow_core::git::remote_query::HttpAuth),
}

impl RunToken {
    /// The token from [`TOKEN_ENV`], removed from this process's
    /// environment so no process the run starts inherits it.
    fn take() -> Self {
        let value = std::env::var_os(TOKEN_ENV);
        std::env::remove_var(TOKEN_ENV);
        match value {
            None => Self::Absent,
            Some(value) if value.is_empty() => Self::Absent,
            Some(value) => match value.into_string() {
                Ok(token) => Self::Given(token),
                Err(_) => Self::Withheld("it is not valid UTF-8".into()),
            },
        }
    }

    /// Bind a given token to `destination`, which must be the repository
    /// the hosted runner names (`GITHUB_SERVER_URL`, `GITHUB_REPOSITORY`):
    /// a later step cannot change those values, so a rewritten `origin`
    /// or `--destination` never receives the token.
    fn bind(self, destination: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Self {
        let Self::Given(token) = self else {
            return self;
        };
        let Some(url) = destination else {
            return Self::Withheld("this run has no destination".into());
        };
        let server = env("GITHUB_SERVER_URL").unwrap_or_default();
        let repository = env("GITHUB_REPOSITORY").unwrap_or_default();
        match codeflow_core::git::remote_query::HttpAuth::for_run(url, &token, &server, &repository)
        {
            Ok(auth) => Self::Sent(auth),
            Err(why) => Self::Withheld(why),
        }
    }

    /// The credential to send, when one is bound.
    pub(super) fn auth(&self) -> Option<&codeflow_core::git::remote_query::HttpAuth> {
        match self {
            Self::Sent(auth) => Some(auth),
            _ => None,
        }
    }

    /// What this run gave the destination, and the fix, for a lookup the
    /// destination refused.
    pub(super) fn fix(&self) -> String {
        match self {
            Self::Absent | Self::Given(_) => format!(
                "The missing input is {TOKEN_ENV}: pass the run's token to the codeflow ci step (`{TOKEN_ENV}: ${{{{ github.token }}}}`) with `permissions: contents: read`."
            ),
            Self::Withheld(why) => format!(
                "{TOKEN_ENV} was given but not sent ({why}); it is sent only to this run's own repository over HTTPS."
            ),
            Self::Sent(_) => format!(
                "The destination did not accept the run's token ({TOKEN_ENV}); the job needs `permissions: contents: read` on this repository."
            ),
        }
    }
}

/// Auto-detect the target branch NAME of a pull request. Verified variable
/// names: GitHub `GITHUB_BASE_REF`; GitLab
/// `CI_MERGE_REQUEST_TARGET_BRANCH_NAME`; Bitbucket
/// `BITBUCKET_PR_DESTINATION_BRANCH`.
/// A value that breaks Git's branch-name rules (`main~1`) names no target.
fn detect_target<F: Fn(&str) -> Option<String>>(env: F) -> Option<String> {
    let branch = |value: String| is_branch_name(&value).then_some(value);
    env("GITHUB_BASE_REF")
        .and_then(branch)
        .or_else(|| env("CI_MERGE_REQUEST_TARGET_BRANCH_NAME").and_then(branch))
        .or_else(|| env("BITBUCKET_PR_DESTINATION_BRANCH").and_then(branch))
}

/// Normalize a branch name or branch ref (`origin/main` names `main`);
/// a commit id or revision expression names no branch.
fn named_branch(base: &str) -> Option<String> {
    let hex = base.len() >= 7 && base.chars().all(|c| c.is_ascii_hexdigit());
    let name = base
        .strip_prefix("refs/heads/")
        .or_else(|| {
            base.strip_prefix("refs/remotes/")
                .and_then(|rest| rest.split_once('/').map(|(_, branch)| branch))
        })
        .or_else(|| base.strip_prefix("origin/"))
        .unwrap_or(base);
    (!hex && !name.is_empty() && !name.contains(['~', '^', ':', '@'])).then(|| name.to_string())
}

/// `origin`'s fetch URL: `Ok(None)` when the repository has no such remote
/// (or it has no URL), an error when the URL is not valid UTF-8. The URL names
/// the destination whose policy judges the push, so an unreadable one refuses
/// instead of reading as absent (OS text rule, issue 79).
fn origin_url(root: &Path) -> Result<Option<String>, String> {
    let out = codeflow_core::workgraph::history::command()
        .arg("-C")
        .arg(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .map_err(|error| format!("cannot query origin URL: {error}"))?;
    if !out.status.success() {
        return if out.status.code() == Some(2) {
            Ok(None)
        } else {
            Err(format!("cannot query origin URL: {}", out.status))
        };
    }
    let bytes = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    let url = std::str::from_utf8(bytes)
        .map_err(|_| {
            "the URL of `origin` is not valid UTF-8, so its policy cannot be asked".to_string()
        })?
        .to_string();
    // Only git's own newline is framing: a path may end in a carriage return.
    Ok((!url.is_empty()).then_some(url))
}

/// Auto-detect the head branch context. Verified variable names:
/// GitHub `GITHUB_HEAD_REF`; GitLab `CI_MERGE_REQUEST_SOURCE_BRANCH_NAME` then
/// `CI_COMMIT_REF_NAME`; Bitbucket `BITBUCKET_BRANCH`.
fn detect_branch<F: Fn(&str) -> Option<String>>(env: F) -> Option<(String, &'static str)> {
    [
        "GITHUB_HEAD_REF",
        "CI_MERGE_REQUEST_SOURCE_BRANCH_NAME",
        "CI_COMMIT_REF_NAME",
        "BITBUCKET_BRANCH",
    ]
    .into_iter()
    .find_map(|key| env(key).map(|name| (name, key)))
}

fn detected_head(
    env: impl Fn(&str) -> Option<String>,
    key: &'static str,
) -> (String, &'static str) {
    env(key).map_or_else(|| ("HEAD".into(), "checkout HEAD"), |head| (head, key))
}

// ---------------------------------------------------------------------------
// git / env plumbing (the thin, side-effecting shell around the pure fns)
// ---------------------------------------------------------------------------

/// Read the PR body from `--pr-body`, then `--pr-body-file`, then the
/// `CODEFLOW_PR_BODY` env var. Returns `Ok(None)` (check not requested) when
/// none is set. An unreadable `--pr-body-file` is a hard error — the flag
/// explicitly requested the check, and falling through to the env var would
/// scan a different body than the one named (or silently skip the check).
fn resolve_pr_body(
    args: &CiArgs,
    environment: &BTreeMap<String, String>,
) -> Result<Option<String>, String> {
    if let Some(body) = &args.pr_body {
        return Ok(Some(body.clone()));
    }
    if let Some(path) = &args.pr_body_file {
        return match std::fs::read_to_string(path) {
            Ok(body) => Ok(Some(body)),
            Err(e) => Err(format!(
                "could not read --pr-body-file {}: {e}",
                path.display()
            )),
        };
    }
    let body = environment.get(PR_BODY_ENV).cloned();
    if body.is_none()
        && environment
            .get("BITBUCKET_PR_ID")
            .is_some_and(|value| !value.is_empty())
    {
        let finding = codeflow_core::remedy::Finding::new(
            "the Bitbucket pull request body was not supplied; body checks skipped",
            codeflow_core::remedy::CI_BODY_UNSUPPLIED.remedy(),
        );
        eprintln!("{}", finding.line("codeflow ci", "warning"));
        Ok(None)
    } else if is_pr_event(|key| environment.get(key).cloned()) {
        Ok(Some(body.unwrap_or_default()))
    } else {
        Ok(body.filter(|value| !value.is_empty()))
    }
}

/// Resolve the first base candidate that names a real commit, returning its sha.
fn resolve_base(root: &Path, candidates: &[String]) -> Result<Option<String>, String> {
    for candidate in candidates {
        if let Some(sha) = rev_parse(root, candidate)? {
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

/// Git's own refusal of a base candidate, when it stopped on one rather than
/// finding no such commit: `--quiet` keeps a missing rev silent, so any
/// message is git's cause, such as a corrupt base object.
fn base_refusal(root: &Path, candidates: &[String]) -> Option<String> {
    candidates.iter().find_map(|candidate| {
        let out = codeflow_core::workgraph::history::command()
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{candidate}^{{commit}}"))
            .output()
            .ok()?;
        let said = String::from_utf8_lossy(&out.stderr);
        let first = said.lines().map(str::trim).find(|line| !line.is_empty())?;
        (!out.status.success()).then(|| first.to_string())
    })
}

/// `git rev-parse --verify --quiet <rev>^{commit}` — returns the resolved sha,
/// or `None` when the rev does not name a commit. A full ref name
/// (`refs/...` without revision syntax) must exist exactly: when it does
/// not, Git would match `refs/heads/<rev>` or `refs/tags/<rev>` instead, so
/// a local ref named `refs/remotes/origin/main` could stand in for an absent
/// remote-tracking ref.
fn rev_parse(root: &Path, rev: &str) -> Result<Option<String>, String> {
    if is_full_ref(rev) && !exact_ref_exists(root, rev)? {
        return Ok(None);
    }
    let out = codeflow_core::workgraph::history::command()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("{rev}^{{commit}}"))
        .output()
        .map_err(|error| format!("cannot read revision {rev}: {error}"))?;
    if !out.status.success() {
        if out.status.code() == Some(1) && out.stderr.is_empty() {
            return Ok(None);
        }
        return Err(format!(
            "cannot read revision {rev}: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let text = String::from_utf8(out.stdout)
        .map_err(|error| format!("cannot read revision id: {error}"))?;
    let sha = text.strip_suffix('\n').unwrap_or(&text);
    if sha.is_empty() || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("cannot read Git revision id".into());
    }
    Ok(Some(sha.to_string()))
}

/// Whether `rev` is a full ref name rather than a revision expression.
pub(super) fn is_full_ref(rev: &str) -> bool {
    rev.starts_with("refs/")
        && !rev.contains(['~', '^', ':', '?', '*', '[', '\\', ' '])
        && !rev.contains("@{")
}

/// `git show-ref --verify --quiet <name>`: whether exactly that ref exists.
pub(super) fn exact_ref_exists(root: &Path, name: &str) -> Result<bool, String> {
    let out = codeflow_core::workgraph::history::command()
        .arg("-C")
        .arg(root)
        .args(["show-ref", "--verify", "--quiet"])
        .arg(name)
        .output()
        .map_err(|error| format!("cannot read ref {name}: {error}"))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("cannot read ref {name}: Git exited {}", out.status)),
    }
}

/// Enumerate the commits in `base..head`, newest first, as (sha, stored
/// message) records flagged merge or not. Git log supplies revision identities;
/// messages come from stored objects so Git cannot recode their bytes.
fn enumerate_commits(root: &Path, base: &str, head: &str) -> Result<Vec<CommitRecord>, String> {
    let out = codeflow_core::workgraph::history::command()
        .arg("-C")
        .arg(root)
        .args(["log", "-z", "--format=%H %P%n"])
        .arg(format!("{base}..{head}"))
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let log = std::str::from_utf8(&out.stdout)
        .map_err(|error| format!("cannot decode Git commit identities as UTF-8: {error}"))?;
    let mut records = parse_log(log);
    if !records.is_empty() {
        let repo = codeflow_core::hooks::repo::open(root)?
            .ok_or("cannot read stored commit messages: repository is absent")?;
        let objects = repo.odb().map_err(|error| error.to_string())?;
        for record in &mut records {
            let commit = repo
                .revparse_single(&record.sha)
                .and_then(|object| object.peel_to_commit())
                .map_err(|error| format!("cannot read commit {}: {error}", record.sha))?;
            let object = objects
                .read(commit.id())
                .map_err(|error| format!("cannot read commit {}: {error}", record.sha))?;
            let bytes = object.data();
            let message = bytes
                .windows(2)
                .position(|pair| pair == b"\n\n")
                .map(|index| &bytes[index + 2..])
                .ok_or_else(|| {
                    format!(
                        "cannot read commit {}: missing message separator",
                        record.sha
                    )
                })?;
            record.message = std::str::from_utf8(message)
                .map_err(|error| format!("cannot decode Git commit messages as UTF-8: {error}"))?
                .to_string();
        }
    }
    // Populate each commit's touched files for the contract-surface tripwire
    // (ADR-0020), read apart from the log so its -z parse stays unambiguous.
    let singles: Vec<&str> = records
        .iter()
        .filter(|rec| !rec.is_merge)
        .map(|rec| rec.sha.as_str())
        .collect();
    let mut files = commit_files(root, &singles)?;
    for rec in records.iter_mut().filter(|rec| !rec.is_merge) {
        rec.files = files.remove(&rec.sha).unwrap_or_default();
    }
    Ok(records)
}

/// Lines the range adds under the policy-character trees, diffed from the
/// merge-base of `base` and `head` (what the PR itself adds). Rename detection
/// keeps a moved file's unchanged lines grandfathered. `--text` stops a
/// `-diff` or `binary` attribute from hiding a text addition behind a
/// binary-files summary; a patch is skipped as binary only by the content of
/// its new-side blob, named by the full object id in its `index` line.
///
/// A file whose head bytes are exactly the whole-file managed asset this
/// binary ships for that path is scaffold content, not the project's, so its
/// lines are skipped: a scaffold or `codeflow update` range never fails on
/// the managed skills it installs. The proof is the embedded asset, never the
/// project's `.codeflow/manifest.json`, which the change itself can write. An
/// edited file, or one from another scaffold version, does not match and is
/// scanned.
fn added_lines(root: &Path, base: &str, head: &str) -> Result<Vec<AddedLine>, String> {
    let merge_base = git_stdout(root, &["merge-base", base, head])?;
    let merge_base = merge_base.strip_suffix('\n').unwrap_or(&merge_base);
    let mut args = vec![
        // OS text rule (issue 79): paths are printed quoted with octal escapes,
        // so the header parse reads each path's exact bytes (`unquote_git_path`)
        // and a decode of the whole diff as text never changes a path.
        "-c",
        "core.quotepath=on",
        "diff-tree",
        "-r",
        "-p",
        "-M",
        "--unified=0",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--text",
        "--full-index",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        merge_base,
        head,
        "--",
    ];
    args.extend(standards::POLICY_CHARACTER_TREES);
    let lines = parse_added_lines(&git_stdout(root, &args)?)?;
    let blobs: BTreeSet<&str> = lines.iter().filter_map(|l| l.blob.as_deref()).collect();
    let contents = read_blobs(root, &blobs.into_iter().collect::<Vec<_>>())?;
    let shipped = shipped_scaffold();
    // Decided once per file, not per line: the shipped asset is read and
    // compared once.
    let mut scanned: BTreeMap<(String, String), bool> = BTreeMap::new();
    // A line without a blob id cannot be classified, so it is scanned.
    Ok(lines
        .into_iter()
        .filter(|added| {
            let Some((blob, content)) = added
                .blob
                .as_ref()
                .and_then(|b| contents.get(b).map(|content| (b, content)))
            else {
                return true;
            };
            *scanned
                .entry((added.path.clone(), blob.clone()))
                .or_insert_with(|| {
                    !is_binary(content)
                        && !shipped.as_ref().is_some_and(|m| {
                            m.installs_verbatim(&EmbeddedAssets, &added.path, content)
                        })
                })
        })
        .collect())
}

/// This binary's own scaffold map. A map that will not load is reported and
/// skips nothing, so every file is scanned.
fn shipped_scaffold() -> Option<ScaffoldManifest> {
    ScaffoldManifest::load(&EmbeddedAssets)
        .map_err(|error| {
            let finding = codeflow_core::remedy::Finding::new(
                format!(
                    "cannot load the shipped scaffold manifest ({error}); managed files are scanned like any other"
                ),
                codeflow_core::remedy::SCAFFOLD_MANIFEST_BROKEN.remedy(),
            );
            eprintln!("{}", finding.line("codeflow ci", "warning"));
        })
        .ok()
}

/// Git's own binary heuristic, applied to content instead of attributes: a
/// NUL byte in the first 8000 bytes of the blob.
const BINARY_SNIFF_BYTES: usize = 8000;

fn is_binary(content: &[u8]) -> bool {
    content
        .iter()
        .take(BINARY_SNIFF_BYTES)
        .any(|byte| *byte == 0)
}

/// The content of `blobs` (full object ids), read in one
/// `git cat-file --batch`. An id Git cannot read is an error, never a pass.
fn read_blobs(root: &Path, blobs: &[&str]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if blobs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut input = String::new();
    for blob in blobs {
        input.push_str(blob);
        input.push('\n');
    }
    let out = git_with_stdin(root, &["cat-file", "--batch"], &input)?;
    parse_batch(&out, blobs)
}

/// Run `git <args>` in `root` with `input` on stdin and return its stdout.
/// The input is written from its own thread, so a large output cannot
/// deadlock the pipes.
fn git_with_stdin(root: &Path, args: &[&str], input: &str) -> Result<Vec<u8>, String> {
    let out = codeflow_core::git::output_with_input(
        codeflow_core::workgraph::history::command()
            .arg("-C")
            .arg(root)
            .args(args),
        input.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

/// Read `git cat-file --batch` output for `queried` blob ids, in order.
fn parse_batch(stdout: &[u8], queried: &[&str]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut contents = BTreeMap::new();
    let mut rest = stdout;
    for blob in queried {
        let end = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or("git cat-file: truncated output")?;
        let header = std::str::from_utf8(&rest[..end])
            .map_err(|error| format!("git cat-file: header is not valid UTF-8: {error}"))?;
        rest = &rest[end + 1..];
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            return Err(format!("git cat-file: cannot read blob {blob}: {header}"));
        }
        let size: usize = header
            .rsplit(' ')
            .next()
            .and_then(|field| field.parse().ok())
            .ok_or_else(|| format!("git cat-file: bad header {header:?}"))?;
        let content = rest.get(..size).ok_or("git cat-file: truncated content")?;
        contents.insert((*blob).to_string(), content.to_vec());
        rest = rest.get(size + 1..).unwrap_or_default();
    }
    Ok(contents)
}

/// Run `git -C root <args>` and return its stdout, or its stderr as the error.
fn git_stdout(root: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&git_bytes(root, args)?).into_owned())
}

/// [`git_stdout`] as the exact bytes, for output that holds paths.
fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = codeflow_core::workgraph::history::command()
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

/// Parse a zero-context unified diff into the lines it adds, with each line's
/// number in the new file. Hunk line counts decide where a hunk ends, so an
/// added line whose text begins with `++ ` is never mistaken for a header.
fn parse_added_lines(diff: &str) -> Result<Vec<AddedLine>, String> {
    let mut out = Vec::new();
    let mut path: Option<String> = None;
    let mut blob: Option<String> = None;
    let (mut old_left, mut new_left, mut new_line) = (0usize, 0usize, 0usize);
    for line in diff.split('\n') {
        if old_left == 0 && new_left == 0 {
            if line.starts_with("diff --git ") {
                (path, blob) = (None, None);
            } else if let Some(ids) = line.strip_prefix("index ") {
                blob = index_new_blob(ids);
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                path = diff_path(rest)?;
            } else if let Some(header) = line.strip_prefix("@@ ") {
                if let Some((old_count, start, new_count)) = hunk_header(header) {
                    (old_left, new_left, new_line) = (old_count, new_count, start);
                }
            }
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => {
                if let Some(p) = &path {
                    out.push(AddedLine {
                        path: p.clone(),
                        line: new_line,
                        text: line[1..].to_string(),
                        blob: blob.clone(),
                    });
                }
                new_line += 1;
                new_left = new_left.saturating_sub(1);
            }
            Some(b'-') => old_left = old_left.saturating_sub(1),
            Some(b' ') => {
                new_line += 1;
                new_left = new_left.saturating_sub(1);
                old_left = old_left.saturating_sub(1);
            }
            // `\ No newline at end of file` belongs to the previous line.
            Some(b'\\') => {}
            _ => (old_left, new_left) = (0, 0),
        }
    }
    Ok(out)
}

/// Read the new-side path of a Git diff header. Only /dev/null is absent.
/// Malformed quoted path text refuses both `added_lines` and `conflict_markers`.
fn diff_path(rest: &str) -> Result<Option<String>, String> {
    let decoded = unquote_git_path(rest.strip_suffix('\t').unwrap_or(rest))
        .ok_or_else(|| format!("cannot read quoted Git diff path {rest:?}"))?;
    if decoded == "/dev/null" {
        return Ok(None);
    }
    decoded
        .strip_prefix("b/")
        .map(|path| Some(path.to_string()))
        .ok_or_else(|| format!("cannot read new-side Git diff path {rest:?}"))
}

/// The new blob id of an `index <old>..<new>[ <mode>]` patch line.
fn index_new_blob(ids: &str) -> Option<String> {
    let (_, new) = ids.split_once("..")?;
    let new = new.split(' ').next()?;
    (!new.is_empty() && new.bytes().all(|b| b.is_ascii_hexdigit())).then(|| new.to_string())
}

/// Decode a name Git printed in C-style quotes: `\"`, `\\`, the control
/// escapes and three-digit octal bytes. An unquoted name is returned as is;
/// `None` means the quoting is unproven; `diff_path` returns a cannot-read
/// error, which `added_lines` and `conflict_markers` propagate as refusal.
fn unquote_git_path(raw: &str) -> Option<String> {
    let Some(inner) = raw.strip_prefix('"') else {
        return Some(raw.to_string());
    };
    let inner = inner.strip_suffix('"')?.as_bytes();
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0;
    while i < inner.len() {
        let byte = inner[i];
        i += 1;
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let escape = *inner.get(i)?;
        i += 1;
        out.push(match escape {
            b'a' => 0x07,
            b'b' => 0x08,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 0x0b,
            b'f' => 0x0c,
            b'r' => b'\r',
            b'"' => b'"',
            b'\\' => b'\\',
            b'0'..=b'3' => {
                let digits = inner.get(i - 1..i + 2)?;
                i += 2;
                let text = std::str::from_utf8(digits).ok()?;
                u8::from_str_radix(text, 8).ok()?
            }
            _ => return None,
        });
    }
    // OS text rule (issue 79): the path is kept as its storage key, so a path
    // that is not valid UTF-8 stays its own path and never reads as a lossy
    // lookalike; valid text is unchanged.
    Some(codeflow_core::git::GitName::from_bytes(&out).storage_key())
}

/// Parse `-a[,b] +c[,d] @@ ...` into (old count, new start, new count).
fn hunk_header(header: &str) -> Option<(usize, usize, usize)> {
    let mut parts = header.split(' ');
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let count = |range: &str| -> Option<(usize, usize)> {
        match range.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((range.parse().ok()?, 1)),
        }
    };
    let (_, old_count) = count(old)?;
    let (new_start, new_count) = count(new)?;
    Some((old_count, new_start, new_count))
}

/// Files each of `shas` (non-merge commits) touches against its parent, read
/// in one `git diff-tree --stdin -r` instead of a process per commit. A root
/// commit, as before, lists none. `--raw -z` keeps the parse unambiguous: a
/// path always follows a `:` status field, so any other field is the next
/// commit's id. Obtaining errors refuse the inventory rather than omit files.
fn commit_files(root: &Path, shas: &[&str]) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if shas.is_empty() {
        return Ok(files);
    }
    let mut input = String::new();
    for sha in shas {
        input.push_str(sha);
        input.push('\n');
    }
    let out = git_with_stdin(root, &["diff-tree", "--stdin", "-r", "--raw", "-z"], &input)?;
    // Fields are git's ASCII (ids, modes) or a path. A path is kept as its
    // storage key (OS text rule, issue 79), never as a lossy spelling.
    let mut fields = out.split(|byte| *byte == 0);
    let mut commit: Option<String> = None;
    while let Some(field) = fields.next() {
        if field.starts_with(b":") {
            let path = fields.next().ok_or("cannot read diff-tree path")?;
            let sha = commit.as_ref().ok_or("cannot read diff-tree commit id")?;
            {
                files
                    .entry(sha.clone())
                    .or_default()
                    .push(codeflow_core::git::GitName::from_bytes(path).storage_key());
            }
        } else {
            let text = std::str::from_utf8(field)
                .map_err(|error| format!("cannot read diff-tree commit id: {error}"))?;
            let text = text.strip_suffix('\n').unwrap_or(text);
            if !text.is_empty() {
                commit = Some(text.to_string());
            }
        }
    }
    Ok(files)
}

/// Parse the NUL-delimited `git log --format=%H %P%n%B` output into records;
/// more than one parent after the sha marks a merge.
fn parse_log(stdout: &str) -> Vec<CommitRecord> {
    stdout
        .split('\0')
        .filter(|rec| !rec.is_empty() && *rec != "\n")
        .filter_map(|rec| {
            let (header, message) = rec.split_once('\n')?;
            let mut ids = header.split(' ');
            let sha = ids.next()?.to_string();
            Some(CommitRecord {
                sha,
                message: message.to_string(),
                files: Vec::new(),
                is_merge: ids.count() > 1,
            })
        })
        .collect()
}

/// First 8 chars of a sha for display; the full string when shorter.
fn short(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

/// The version of the `--read-release-impact` answer. Raise it whenever a
/// reading's shape or meaning changes: `scripts/release.py` refuses any
/// other version (its `READER_PROTOCOL`), so a stale binary cannot answer
/// with older semantics in the same shape.
const READ_PROTOCOL: u32 = 1;

/// `codeflow ci --read-release-impact`: the PR-body reading `release.py`
/// takes from this binary, so the release calculator and this check read a
/// body with one parser (TSK-147 F4). Exit 2 on input that is not a JSON
/// array of strings.
fn read_release_impact() -> i32 {
    let step_timeout = match std::env::var_os(STEP_TIMEOUT_ENV) {
        Some(raw) => {
            let Ok(text) = raw.into_string() else {
                eprintln!(
                    "codeflow ci --read-release-impact: cannot read {STEP_TIMEOUT_ENV} as UTF-8"
                );
                return 2;
            };
            let mut env = BTreeMap::new();
            env.insert(STEP_TIMEOUT_ENV.to_string(), text);
            match resolve_step_timeout_env(&env) {
                Ok(limit) => limit,
                Err(error) => {
                    eprintln!(
                        "codeflow ci --read-release-impact: {}",
                        codeflow_core::git::display_message(&error)
                    );
                    return 2;
                }
            }
        }
        None => Duration::from_secs(DEFAULT_STEP_TIMEOUT_SECONDS),
    };
    let step = StepGuard::start_quiet(
        "read-release-impact",
        step_timeout,
        true,
        Duration::ZERO,
        None,
    );
    let mut input = String::new();
    if let Err(error) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input) {
        eprintln!(
            "codeflow ci --read-release-impact: cannot read stdin: {error}",
            error = crate::cmd::shown(&error)
        );
        return 2;
    }
    let bodies: Vec<String> = match serde_json::from_str(&input) {
        Ok(bodies) => bodies,
        Err(error) => {
            eprintln!(
                "codeflow ci --read-release-impact: stdin must be a JSON array of PR body strings: {error}", error = crate::cmd::shown(&error)
            );
            return 2;
        }
    };
    let readings: Vec<serde_json::Value> =
        bodies.iter().map(|body| pr_body::reading(body)).collect();
    let answer = serde_json::json!({ "protocol": READ_PROTOCOL, "readings": readings });
    // Values exact, no hidden character in the bytes (TSK-388).
    let text = codeflow_core::git::display_json(&answer.to_string());
    if let Err(violation) = step.finish(None) {
        emit_progress(&violation.render("ci"));
        return 1;
    }
    match std::io::Write::write_all(&mut std::io::stdout().lock(), text.as_bytes()) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!(
                "codeflow ci --read-release-impact: cannot write stdout: {error}",
                error = crate::cmd::shown(&error)
            );
            2
        }
    }
}

#[cfg(test)]
mod tests {
    /// A repository whose `main` holds `base` and whose `HEAD` (`feat/x`)
    /// then commits `head`, each a list of (path, text).
    fn r24_range(base: &[(&str, &str)], head: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let out = codeflow_core::git::command()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(root)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let write = |files: &[(&str, &str)]| {
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
        };
        git(&["init", "-q", "-b", "main"]);
        write(base);
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", "chore: base"]);
        git(&["switch", "-q", "-c", "feat/x"]);
        write(head);
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", "chore: head"]);
        dir
    }

    /// Delete the loose object `spec` names, as a damaged clone lacks it.
    fn r24_remove(root: &std::path::Path, spec: &str) {
        let out = codeflow_core::git::command()
            .args(["rev-parse", spec])
            .current_dir(root)
            .output()
            .unwrap();
        let id = String::from_utf8(out.stdout).unwrap().trim().to_string();
        std::fs::remove_file(root.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
    }

    const R24_POLICY: &str = ".codeflow/policy.json";
    const R24_BASE: &str = r#"{"git": {"security_review": "block", "dep_audit": "warn"}}"#;

    fn r24_base_levels() -> serde_json::Value {
        serde_json::from_str(R24_BASE).unwrap()
    }

    /// Issue 79: a head policy that does not parse leaves each level's
    /// change unknown; it is named so, never read as both keys removed.
    #[test]
    fn r24_a_head_policy_that_does_not_parse_is_named_unknown() {
        let dir = r24_range(&[(R24_POLICY, R24_BASE)], &[(R24_POLICY, "{ not json")]);
        let notes = super::security_level_notes(dir.path(), &Ok(Some(r24_base_levels())), "HEAD")
            .join("\n");
        for (key, was) in [("security_review", "block"), ("dep_audit", "warn")] {
            assert!(
                notes.contains(&format!(
                    "whether this change lowers git.{key} ({was} on the target) cannot be told: the head's .codeflow/policy.json does not parse"
                )),
                "{notes}"
            );
        }
        assert!(!notes.contains("this change removes"), "{notes}");
    }

    /// Issue 79: a head policy that cannot be read is named, never passed
    /// over as a change that keeps every level.
    #[test]
    fn r24_a_head_policy_that_cannot_be_read_is_named_unknown() {
        let dir = r24_range(
            &[(R24_POLICY, R24_BASE)],
            &[(
                R24_POLICY,
                r#"{"git": {"security_review": "off", "dep_audit": "warn"}}"#,
            )],
        );
        r24_remove(dir.path(), &format!("HEAD:{R24_POLICY}"));
        let notes = super::security_level_notes(dir.path(), &Ok(Some(r24_base_levels())), "HEAD")
            .join("\n");
        assert!(
            notes.contains(
                "whether this change lowers git.security_review (block on the target) cannot be told: the head's .codeflow/policy.json cannot be read"
            ),
            "{notes}"
        );
    }

    /// Issue 79: a head tree that cannot be read leaves the setup hook's
    /// change unknown, never read as the hook removed.
    #[test]
    fn r24_a_setup_hook_that_cannot_be_read_is_named_unknown() {
        let dir = r24_range(
            &[(".codeflow/ci-setup.sh", "export X=1\n")],
            &[(".codeflow/ci-setup.sh", "export X=2\n")],
        );
        assert!(super::setup_hook_note(dir.path(), "main", "HEAD")
            .is_some_and(|note| note.contains("this change edits .codeflow/ci-setup.sh")));
        r24_remove(dir.path(), "HEAD:.codeflow");
        let note = super::setup_hook_note(dir.path(), "main", "HEAD").unwrap_or_default();
        assert!(
            note.contains("whether this change edits .codeflow/ci-setup.sh, which runs in the gates job before `codeflow test`, cannot be told"),
            "{note}"
        );
    }

    /// Issue 79: the review row check reads the task record strictly. A
    /// record the head holds but whose blob cannot be read refuses, never
    /// passes as a record with no row to check; a record the head does not
    /// hold has none.
    #[test]
    fn r24_review_row_check_refuses_a_record_it_cannot_read() {
        const RECORD: &str = "project-management/tasks/TSK-001.md";
        let body = "## Reviews\n| peer | 0123456 | approved |\n";
        let git = super::GitPolicy::default();
        let dir = r24_range(&[], &[("README.md", "readme\n")]);
        assert!(super::review_row_check(dir.path(), &git, body, "HEAD", "TSK-001").is_none());
        let dir = r24_range(&[], &[(RECORD, "---\nid: TSK-001\n---\n")]);
        r24_remove(dir.path(), &format!("HEAD:{RECORD}"));
        let violation = super::review_row_check(dir.path(), &git, body, "HEAD", "TSK-001")
            .expect("an unreadable record refuses");
        assert_eq!(
            violation.rule,
            codeflow_core::workgraph::acceptance::BINDING_RULE
        );
        assert!(
            violation.message.contains("cannot read TSK-001's record"),
            "{}",
            violation.message
        );
    }
    #[cfg(unix)]
    #[test]
    fn r22_own_preflight_reader_failures_block_with_planning_off() {
        use std::ffi::OsStr;
        for defect in ["none", "ref", "record"] {
            let dir = tempfile::tempdir().unwrap();
            repo_with_commit(dir.path(), &[b"seed"]);
            run_git(
                dir.path(),
                &[OsStr::new("branch"), OsStr::new("-M"), OsStr::new("main")],
                b"",
            );
            std::fs::create_dir_all(dir.path().join("project-management/tasks")).unwrap();
            std::fs::write(dir.path().join("project-management/tasks/TSK-001.md"), "---\nid: TSK-001\nepic_id: null\nstandalone_reason: bounded repair\nintegration_target: main\ntitle: repair\nstatus: todo\nwork_type: fix\nspecs: []\ndepends_on: []\ncreated: 2026-07-29\n---\n\n## Description\nRepair the implementation.\n\n## Acceptance Criteria\n- AC-1 repair verified\n").unwrap();
            if defect == "record" {
                std::fs::write(
                    dir.path().join("project-management/tasks/TSK-002.md"),
                    b"\xff",
                )
                .unwrap();
            }
            run_git(dir.path(), &[OsStr::new("add"), OsStr::new(".")], b"");
            run_git(
                dir.path(),
                &[
                    OsStr::new("commit"),
                    OsStr::new("-qm"),
                    OsStr::new("chore: plan"),
                ],
                b"",
            );
            let head = run_git(
                dir.path(),
                &[OsStr::new("rev-parse"), OsStr::new("HEAD")],
                b"",
            );
            if defect == "ref" {
                std::fs::write(dir.path().join(".git/refs/heads/main"), "invalid ref\n").unwrap();
            }
            let mut tagged = Vec::new();
            evaluate_work_start(
                dir.path(),
                "task/TSK-001-fix",
                &head,
                &[],
                PolicyLevel::Off,
                false,
                &mut tagged,
            );
            if defect == "none" {
                assert!(tagged
                    .iter()
                    .all(|finding| finding.violation.level != PolicyLevel::Block));
            } else {
                assert!(
                    tagged
                        .iter()
                        .any(|finding| finding.violation.rule == "work.tracking_state"
                            && finding.violation.level == PolicyLevel::Block),
                    "{defect}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn r22_commit_message_invalid_utf8_is_refused() {
        use std::ffi::OsStr;
        let dir = tempfile::tempdir().unwrap();
        let base = repo_with_commit(dir.path(), &[b"seed"]);
        let tree = run_git(
            dir.path(),
            &[OsStr::new("rev-parse"), OsStr::new("HEAD^{tree}")],
            b"",
        );
        for encoding in ["", "encoding ISO-8859-1\n"] {
            let mut raw = format!("tree {tree}\nparent {base}\nauthor Test <test@example.invalid> 1 +0000\ncommitter Test <test@example.invalid> 1 +0000\n{encoding}\nfix: ").into_bytes();
            raw.extend_from_slice(b"caf\xff\n");
            let head = run_git(
                dir.path(),
                &[
                    OsStr::new("hash-object"),
                    OsStr::new("-t"),
                    OsStr::new("commit"),
                    OsStr::new("-w"),
                    OsStr::new("--stdin"),
                ],
                &raw,
            );
            let error = enumerate_commits(dir.path(), &base, &head).err().unwrap();
            assert!(error.contains("commit messages as UTF-8"), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn r22_commit_enumeration_preserves_empty_range_and_valid_message() {
        use std::ffi::OsStr;
        let dir = tempfile::tempdir().unwrap();
        let base = repo_with_commit(dir.path(), &[b"seed"]);
        assert!(enumerate_commits(dir.path(), &base, &base)
            .unwrap()
            .is_empty());
        run_git(
            dir.path(),
            &[
                OsStr::new("commit"),
                OsStr::new("--allow-empty"),
                OsStr::new("-qm"),
                OsStr::new("fix: café"),
            ],
            b"",
        );
        let commits = enumerate_commits(dir.path(), &base, "HEAD").unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].message.trim(), "fix: café");
    }

    #[cfg(unix)]
    #[test]
    fn r20_protected_base_distinguishes_present_and_missing_remote_refs() {
        use std::ffi::OsStr;
        let directory = tempfile::tempdir().unwrap();
        let head = repo_with_commit(directory.path(), &[b"seed"]);
        run_git(
            directory.path(),
            &[
                OsStr::new("update-ref"),
                OsStr::new("refs/remotes/origin/main"),
                OsStr::new(&head),
            ],
            b"",
        );
        let policy = GitPolicy::default();
        assert!(super::protected_base(directory.path(), &policy, "origin/main").unwrap());
        assert!(!super::protected_base(directory.path(), &policy, "origin/missing").unwrap());
        assert!(super::protected_base(directory.path(), &policy, "refs/heads/main").unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn r20_head_config_requires_readable_commit_and_present_blobs() {
        use std::ffi::OsStr;
        let directory = tempfile::tempdir().unwrap();
        let head = repo_with_commit(directory.path(), &[b"seed"]);
        assert_eq!(adopter::check_head_config(directory.path(), &head), None);
        assert_eq!(
            adopter::check_head_config(directory.path(), "missing"),
            Some(2)
        );
        std::fs::create_dir(directory.path().join(".codeflow")).unwrap();
        std::fs::write(directory.path().join(".codeflow/policy.json"), b"{}").unwrap();
        run_git(
            directory.path(),
            &[OsStr::new("add"), OsStr::new(".codeflow")],
            b"",
        );
        run_git(
            directory.path(),
            &[
                OsStr::new("commit"),
                OsStr::new("-qm"),
                OsStr::new("policy"),
            ],
            b"",
        );
        assert_eq!(adopter::check_head_config(directory.path(), "HEAD"), None);
        std::fs::write(directory.path().join(".codeflow/policy.json"), b"\xff").unwrap();
        run_git(
            directory.path(),
            &[OsStr::new("add"), OsStr::new(".codeflow")],
            b"",
        );
        run_git(
            directory.path(),
            &[
                OsStr::new("commit"),
                OsStr::new("-qm"),
                OsStr::new("bad policy"),
            ],
            b"",
        );
        assert_eq!(
            adopter::check_head_config(directory.path(), "HEAD"),
            Some(2)
        );
    }

    #[test]
    fn r20_protected_base_refuses_unreadable_git_config() {
        let directory = tempfile::tempdir().unwrap();
        let initialized = codeflow_core::git::command()
            .args(["init", "--quiet"])
            .arg(directory.path())
            .status()
            .unwrap();
        assert!(initialized.success());
        std::fs::write(directory.path().join(".git/config"), "[broken\n").unwrap();
        let answer = super::protected_base(directory.path(), &GitPolicy::default(), "origin/main");
        assert!(
            answer.is_err(),
            "unreadable reference inventory must refuse, got {answer:?}"
        );
    }

    #[test]
    fn r16_epic_line_requires_proof_and_generic_names_need_no_reader() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!super::verified_epic_line(
            directory.path(),
            "integration/generic",
            &[],
            "HEAD",
            "main"
        )
        .unwrap());
        assert!(super::verified_epic_line(
            directory.path(),
            "integration/EPC-001-proof",
            &[],
            "HEAD",
            "main"
        )
        .is_err());
        assert!(super::verified_epic_line(
            directory.path(),
            "integration/EPC-001-proof",
            &["HEAD".into()],
            "HEAD",
            "main"
        )
        .is_err());
    }

    #[test]
    fn r21_batch_header_refuses_non_utf8() {
        assert!(super::parse_batch(b"\xff blob 1\nx\n", &["blob"]).is_err());
    }

    #[test]
    fn r16_malformed_diff_path_refuses_inventory() {
        assert!(super::parse_added_lines("+++ \"b/bad\\q\"\n").is_err());
        assert!(super::diff_path("b/ok.md").unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn r16_ci_environment_rejects_invalid_present_bytes() {
        use std::os::unix::ffi::OsStringExt;
        let answer = super::ci_environment(|key| {
            (key == "GITHUB_HEAD_REF").then(|| std::ffi::OsString::from_vec(vec![0xff]))
        });
        assert!(answer.unwrap_err().contains("GITHUB_HEAD_REF"));
    }

    #[test]
    fn r15_diff_line_keeps_carriage_return() {
        let lines =
            super::parse_added_lines("diff --git a/a b/a\n+++ b/a\n@@ -0,0 +1 @@\n+payload\r\n")
                .unwrap();
        assert_eq!(lines[0].text, "payload\r");
    }

    /// The reader protocol `release.py` reads is the one this binary
    /// answers; raising one without the other fails here.
    #[test]
    fn release_py_reads_the_protocol_this_binary_answers() {
        let script = include_str!("../../../../scripts/release.py");
        assert!(
            script.contains(&format!("\nREADER_PROTOCOL = {}\n", super::READ_PROTOCOL)),
            "scripts/release.py READER_PROTOCOL differs from READ_PROTOCOL"
        );
    }

    use super::*;
    use codeflow_core::workgraph::classify::ProjectPaths;

    fn git() -> GitPolicy {
        // Existing consumer arrays remain authoritative after update.
        GitPolicy {
            pr_required_sections: vec!["Summary".into(), "Changes".into()],
            ..GitPolicy::default()
        }
    }

    fn commit(sha: &str, message: &str) -> CommitRecord {
        CommitRecord {
            sha: sha.to_string(),
            message: message.to_string(),
            files: Vec::new(),
            is_merge: false,
        }
    }

    fn commit_with_files(sha: &str, message: &str, files: &[&str]) -> CommitRecord {
        CommitRecord {
            sha: sha.to_string(),
            message: message.to_string(),
            files: files.iter().map(|s| (*s).to_string()).collect(),
            is_merge: false,
        }
    }

    /// Round ten on issue 79: an `origin` URL that is not valid UTF-8 refuses;
    /// no `origin` is absent.
    #[test]
    fn an_origin_url_that_is_not_utf8_is_refused_and_no_origin_is_absent() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let init = codeflow_core::git::command()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(init.status.success());
        assert_eq!(origin_url(dir.path()), Ok(None));
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(".git").join("config"))
            .unwrap();
        config
            .write_all(b"[remote \"origin\"]\n\turl = file:///caf\xe9\n")
            .unwrap();
        let error = origin_url(dir.path()).unwrap_err();
        assert!(error.contains("not valid UTF-8"), "{error}");
    }

    #[test]
    fn r17_origin_url_query_failure_is_not_an_absent_remote() {
        let dir = tempfile::tempdir().unwrap();
        assert!(origin_url(dir.path()).is_err());
        assert!(origin_url(&dir.path().join("absent")).is_err());
        assert!(codeflow_core::git::command()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success());
        assert_eq!(origin_url(dir.path()), Ok(None));
        std::fs::write(dir.path().join(".git/config"), "[malformed\n").unwrap();
        assert!(origin_url(dir.path()).is_err());
    }

    /// Round eleven on issue 79: a URL that is a path ending in a carriage
    /// return is that destination, not its sibling without the return.
    #[test]
    fn an_origin_url_keeps_a_trailing_carriage_return() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let init = codeflow_core::git::command()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(init.status.success());
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(".git").join("config"))
            .unwrap();
        config
            .write_all(b"[remote \"origin\"]\n\turl = \"/srv/destination\r\"\n")
            .unwrap();
        assert_eq!(
            origin_url(dir.path()).unwrap().as_deref(),
            Some("/srv/destination\r")
        );
    }

    // -- commit-range evaluation -----------------------------------------

    #[test]
    fn clean_range_passes() {
        let commits = vec![
            commit("aaaa1111", "feat(ci): add codeflow ci command"),
            commit(
                "bbbb2222",
                "fix: handle unborn head\n\n- guard the unborn head case",
            ),
        ];
        let v = evaluate_commits(&git(), &commits);
        assert!(
            v.is_empty(),
            "clean commits produce no violations: {v:?}",
            v = v.len()
        );
    }

    #[test]
    fn malformed_subject_blocks() {
        let commits = vec![commit("aaaa1111", "Added some stuff")];
        let v = evaluate_commits(&git(), &commits);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].violation.rule, "git.commit_format");
        assert_eq!(v[0].violation.level, PolicyLevel::Block);
        assert_eq!(v[0].sha.as_deref(), Some("aaaa1111"));
    }

    #[test]
    fn ai_attribution_trailer_blocks() {
        let msg = "feat: add thing\n\nCo-Authored-By: Claude Fable 5 <noreply@anthropic.com>";
        let v = evaluate_commits(&git(), &[commit("cccc3333", msg)]);
        assert!(v.iter().any(|t| t.violation.rule == "git.ai_attribution"));
        assert!(any_blocking(
            &v.iter().map(|t| t.violation.clone()).collect::<Vec<_>>()
        ));
    }

    #[test]
    fn emoji_in_subject_blocks() {
        let v = evaluate_commits(&git(), &[commit("dddd4444", "feat: ship it \u{1F680}")]);
        assert!(v.iter().any(|t| {
            t.violation.rule == "git.commit_emoji" && t.violation.level == PolicyLevel::Block
        }));
    }

    #[test]
    fn contract_surface_tripwire_warns_in_ci() {
        // ADR-0020: the CI commit-range path inherits the tripwire (it reuses
        // commit_msg_with_files) — an unmarked commit touching a watched surface
        // warns but never blocks.
        let g = GitPolicy {
            breaking_watch_paths: vec!["crates/**/policy.rs".to_string()],
            ..GitPolicy::default()
        };
        let touch = commit_with_files(
            "aaaa0001",
            "feat: add a policy field",
            &["crates/codeflow-core/src/hooks/policy.rs"],
        );
        let v = evaluate_commits(&g, &[touch]);
        let warn = v
            .iter()
            .find(|t| t.violation.rule == "git.breaking_watch_paths")
            .expect("a tripwire warn");
        assert_eq!(warn.violation.level, PolicyLevel::Warn);
        let flat: Vec<Violation> = v.into_iter().map(|t| t.violation).collect();
        assert!(!any_blocking(&flat), "the tripwire must never block");

        // A marked commit on the same surface does not warn.
        let marked = commit_with_files(
            "aaaa0002",
            "feat!: change a policy field\n\nBREAKING CHANGE: renamed key",
            &["crates/codeflow-core/src/hooks/policy.rs"],
        );
        let v = evaluate_commits(&g, &[marked]);
        assert!(!v
            .iter()
            .any(|t| t.violation.rule == "git.breaking_watch_paths"));
    }

    #[test]
    fn story_body_and_long_description_warn() {
        // ADR-0020, note of 2026-12-23: the CI commit-range path reuses
        // git_hook::commit_msg, so a story body is noted at commit_body and
        // an over-long description at commit_length, and neither blocks.
        let story = "feat: add a thing\n\nA prose paragraph explaining the whole story here.";
        let long = format!("fix: {}", "y".repeat(60));
        for (message, rule) in [
            (story, "git.commit_body"),
            (long.as_str(), "git.commit_length"),
        ] {
            let v = evaluate_commits(&git(), &[commit("eeee7777", message)]);
            assert_eq!(v.len(), 1, "{message}");
            assert_eq!(v[0].violation.rule, rule);
            assert_eq!(v[0].violation.level, PolicyLevel::Warn);
        }
    }

    #[test]
    fn exempt_committed_sha_skips_commit_body_while_new_commit_blocks() {
        let exempt_sha = "0123456789abcdef0123456789abcdef01234567";
        let new_sha = "fedcba9876543210fedcba9876543210fedcba98";
        let story = "feat: add a thing\n\nA prose paragraph explaining the whole story here.";
        let policy = GitPolicy {
            commit_body_exempt_commits: vec![exempt_sha.into()],
            ..git()
        };

        let exempt_violations = evaluate_commits(&policy, &[commit(exempt_sha, story)]);
        assert!(
            exempt_violations.is_empty(),
            "reviewed exempt commit must pass commit_body in CI/pre-push: {exempt_violations:?}",
            exempt_violations = exempt_violations.len()
        );

        let mixed = evaluate_commits(
            &policy,
            &[commit(exempt_sha, story), commit(new_sha, story)],
        );
        assert_eq!(mixed.len(), 1, "only the non-exempt commit should fail");
        assert_eq!(mixed[0].sha.as_deref(), Some(new_sha));
        assert_eq!(mixed[0].violation.rule, "git.commit_body");
    }

    #[test]
    fn trailers_strict_by_default_and_opt_in_in_ci() {
        // ADR-0020 amendment: the CI commit path reuses git_hook::commit_msg, so
        // the strict default (a `Refs:` blocks) and the opt-in (once whitelisted,
        // it passes) behave identically to the hook — no drift.
        let strict = evaluate_commits(&git(), &[commit("aaaa1111", "feat: x\n\nRefs: PROJ-1")]);
        assert!(strict.iter().any(|t| t.violation.rule == "git.commit_body"));
        let g = GitPolicy {
            commit_footer_tokens: vec!["Refs".into()],
            ..GitPolicy::default()
        };
        let opted = evaluate_commits(&g, &[commit("bbbb2222", "feat: x\n\nRefs: PROJ-1")]);
        assert!(
            opted.is_empty(),
            "opted-in Refs must pass: {opted:?}",
            opted = opted.len()
        );
    }

    #[test]
    fn ticket_requirement_inherits_in_ci() {
        // keys + required=block → a ticket-less commit blocks in CI too.
        let g = GitPolicy {
            commit_ticket_keys: vec!["Refs".into()],
            commit_ticket_required: PolicyLevel::Block,
            ..GitPolicy::default()
        };
        let missing = evaluate_commits(&g, &[commit("cccc3333", "feat: x\n\n- no ticket")]);
        assert!(missing
            .iter()
            .any(|t| t.violation.rule == "git.commit_ticket"));
        let present = evaluate_commits(&g, &[commit("dddd4444", "feat: x\n\nRefs: PROJ-1")]);
        assert!(!present
            .iter()
            .any(|t| t.violation.rule == "git.commit_ticket"));
    }

    #[test]
    fn warn_level_does_not_block() {
        let g = GitPolicy {
            commit_format: PolicyLevel::Warn,
            ..GitPolicy::default()
        };
        let v = evaluate_commits(&g, &[commit("eeee5555", "Added some stuff")]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].violation.level, PolicyLevel::Warn);
        let flat: Vec<Violation> = v.into_iter().map(|t| t.violation).collect();
        assert!(
            !any_blocking(&flat),
            "a warn-level violation must not block"
        );
    }

    #[test]
    fn off_level_skips() {
        let g = GitPolicy {
            commit_format: PolicyLevel::Off,
            commit_emoji: PolicyLevel::Off,
            ai_attribution: PolicyLevel::Off,
            policy_characters: PolicyLevel::Off,
            ..GitPolicy::default()
        };
        let v = evaluate_commits(&g, &[commit("ffff6666", "Added some stuff \u{2014}")]);
        assert!(v.is_empty(), "off-level checks produce nothing");
    }

    // -- branch-naming ----------------------------------------------------

    #[test]
    fn bad_branch_name_warns_unless_the_project_sets_block() {
        for level in [PolicyLevel::Warn, PolicyLevel::Block] {
            let g = GitPolicy {
                branch_naming: level,
                ..git()
            };
            let t = evaluate_branch(&g, "my-cool-branch").expect("violation");
            assert_eq!(t.violation.rule, "git.branch_naming");
            assert_eq!(t.violation.level, level);
        }
        assert_eq!(git().branch_naming, PolicyLevel::Warn);
    }

    #[test]
    fn good_branch_name_passes() {
        assert!(evaluate_branch(&git(), "feat/codeflow-ci").is_none());
    }

    #[test]
    fn protected_branch_is_exempt_from_naming() {
        assert!(evaluate_branch(&git(), "main").is_none());
        assert!(evaluate_branch(&git(), "master").is_none());
    }

    #[test]
    fn branch_naming_off_skips() {
        let g = GitPolicy {
            branch_naming: PolicyLevel::Off,
            ..GitPolicy::default()
        };
        assert!(evaluate_branch(&g, "my-cool-branch").is_none());
    }

    // -- PR body ----------------------------------------------------------

    #[test]
    fn pr_body_attribution_and_emoji_block() {
        let v = evaluate_pr_body(
            &git(),
            "Summary\n\nGenerated with [Claude Code](x) \u{2728}",
        );
        for rule in ["git.ai_attribution", "git.commit_emoji"] {
            assert!(v
                .iter()
                .any(|x| x.rule == rule && x.level == PolicyLevel::Block));
        }
    }

    #[test]
    fn pr_body_clean_passes() {
        assert!(evaluate_pr_body(&git(), "Summary of a clean PR body.").is_empty());
    }

    /// TSK-422 AC-8: a pull request body that cites a coordination ledger
    /// id is refused; CI reads only the body text, never the ledger.
    #[test]
    fn pr_body_citing_a_ledger_id_blocks() {
        for planted in ["FU-001", "LN-002", "WS-003"] {
            let found = evaluate_pr_body(&git(), &format!("Closes the ask in {planted}."));
            assert!(
                found.iter().any(|v| v.rule == "coord.ledger_citation"
                    && v.level == PolicyLevel::Block
                    && !v.message.contains(planted)),
                "{planted}: {found:?}"
            );
        }
        assert!(evaluate_pr_body(&git(), "Adds FU-NNN follow-ups.").is_empty());
    }

    // -- policy characters (ADR-0067) ---------------------------------------

    // Codex EPC-017 review, finding 3: CI reads committed history, so a
    // retained `#` line is scanned, and a merge message is not exempt.
    #[test]
    fn committed_hash_line_and_merge_message_are_scanned_in_ci() {
        let hash_line = commit("aaaa8888", "feat: add ranges\n\n# pages 1\u{2014}3\n");
        let merge = CommitRecord {
            is_merge: true,
            ..commit("bbbb8888", "Merge branch 'feat/x' \u{2014} tidy\n")
        };
        let v = evaluate_commits(&git(), &[hash_line, merge]);
        for sha in ["aaaa8888", "bbbb8888"] {
            assert!(
                v.iter().any(|t| t.sha.as_deref() == Some(sha)
                    && t.violation.rule == "git.policy_characters"),
                "{sha}: {} finding(s)",
                v.len()
            );
        }
        // The merge gets only the character rule, never the format rules.
        assert_eq!(
            1,
            v.iter()
                .filter(|t| t.sha.as_deref() == Some("bbbb8888"))
                .count()
        );
        let clean = CommitRecord {
            is_merge: true,
            ..commit("cccc8888", "Merge branch 'feat/x'\n")
        };
        assert!(evaluate_commits(&git(), &[clean]).is_empty());
    }

    #[test]
    fn parse_log_marks_merges_from_parent_count() {
        let stdout = "aaaa1111 p1\nfeat: one\n\0bbbb2222 p1 p2\nMerge x\n\0cccc3333 \nroot\n\0";
        let recs = parse_log(stdout);
        let merges: Vec<_> = recs.iter().map(|r| (r.sha.as_str(), r.is_merge)).collect();
        assert_eq!(
            merges,
            [("aaaa1111", false), ("bbbb2222", true), ("cccc3333", false)]
        );
    }

    /// The level this repository uses; the shipped default is warn.
    fn blocking() -> GitPolicy {
        GitPolicy {
            policy_characters: PolicyLevel::Block,
            ..git()
        }
    }

    #[test]
    fn policy_character_warns_by_default_in_ci() {
        let v = evaluate_commits(&git(), &[commit("aaaa6666", "feat: a \u{2014} b\n")]);
        let found = v
            .iter()
            .find(|t| t.violation.rule == "git.policy_characters")
            .expect("a policy_characters finding");
        assert_eq!(found.violation.level, PolicyLevel::Warn);
        let flat: Vec<Violation> = v.into_iter().map(|t| t.violation).collect();
        assert!(!any_blocking(&flat), "the default level must not block");
    }

    #[test]
    fn policy_character_in_commit_body_blocks_in_ci() {
        let v = evaluate_commits(
            &blocking(),
            &[commit(
                "aaaa7777",
                "feat: add ranges\n\n- pages 1\u{2013}3\n",
            )],
        );
        assert!(v.iter().any(|t| t.violation.rule == "git.policy_characters"
            && t.violation.level == PolicyLevel::Block));
    }

    #[test]
    fn pr_body_policy_character_blocks_naming_the_line() {
        let v = evaluate_pr_body(
            &blocking(),
            "## Summary\n\nAdds a check \u{2014} and tests.\n",
        );
        let found = v
            .iter()
            .find(|x| x.rule == "git.policy_characters")
            .expect("a policy_characters finding");
        assert_eq!(found.level, PolicyLevel::Block);
        assert!(found.message.contains("line 3"), "{}", found.message);
        assert!(
            found.message.contains("em dash (U+2014)"),
            "{}",
            found.message
        );
        assert!(found.remedy.contains("a comma, colon"), "{}", found.remedy);
    }

    #[test]
    fn pr_body_hyphen_passes_policy_characters() {
        assert!(evaluate_pr_body(&git(), "Adds a re-run flag; pages 1 to 3.").is_empty());
    }

    fn added(path: &str, line: usize, text: &str) -> AddedLine {
        AddedLine {
            path: path.to_string(),
            line,
            text: text.to_string(),
            blob: None,
        }
    }

    fn in_blob(blob: &str, line: AddedLine) -> AddedLine {
        AddedLine {
            blob: Some(blob.to_string()),
            ..line
        }
    }

    #[test]
    fn added_line_with_policy_character_names_file_and_line() {
        let lines = [
            added("docs/guide.md", 7, "A rule \u{2014} stated."),
            added("project-management/tasks/TSK-001.md", 2, "pages 1\u{2013}3"),
            added(
                ".agents/skills/cf-x/SKILL.md",
                4,
                "a plain line - with a hyphen",
            ),
        ];
        let v = evaluate_added_lines(&git(), &lines);
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[0].message.contains("docs/guide.md:7"), "{}", v[0].message);
        assert!(
            v[0].message.contains("em dash (U+2014)"),
            "{}",
            v[0].message
        );
        assert!(
            v[1].message
                .contains("project-management/tasks/TSK-001.md:2"),
            "{}",
            v[1].message
        );
        assert!(v[0].remedy.contains("grandfathered"), "{}", v[0].remedy);
    }

    #[test]
    fn added_line_outside_the_trees_passes() {
        let lines = [
            added("crates/codeflow-cli/tests/fixture.md", 1, "x \u{2014} y"),
            added("README.md", 3, "x \u{2013} y"),
            added(".codeflow/.baseline/docs/guide.md", 1, "x \u{2014} y"),
        ];
        assert!(evaluate_added_lines(&git(), &lines).is_empty());
    }

    #[test]
    fn added_lines_off_level_skips() {
        let g = GitPolicy {
            policy_characters: PolicyLevel::Off,
            ..GitPolicy::default()
        };
        let lines = [added("docs/guide.md", 1, "x \u{2014} y")];
        assert!(evaluate_added_lines(&g, &lines).is_empty());
        assert!(evaluate_pr_body(&g, "x \u{2014} y").is_empty());
    }

    #[test]
    fn parse_added_lines_tracks_paths_numbers_and_hunk_ends() {
        let diff = "diff --git a/docs/a.md b/docs/a.md\n\
                    index 1..2 100644\n\
                    --- a/docs/a.md\n\
                    +++ b/docs/a.md\n\
                    @@ -3 +3,2 @@ heading\n\
                    -old line\n\
                    +new line\n\
                    +++ looks like a header but is content\n\
                    @@ -10,0 +12 @@\n\
                    +tail\n\
                    \\ No newline at end of file\n\
                    diff --git a/docs/gone.md b/docs/gone.md\n\
                    deleted file mode 100644\n\
                    --- a/docs/gone.md\n\
                    +++ /dev/null\n\
                    @@ -1 +0,0 @@\n\
                    -removed\n\
                    diff --git a/docs/new file.md b/docs/new file.md\n\
                    new file mode 100644\n\
                    --- /dev/null\n\
                    +++ b/docs/new file.md\t\n\
                    @@ -0,0 +1 @@\n\
                    +first\n";
        assert_eq!(
            parse_added_lines(diff).unwrap(),
            vec![
                in_blob("2", added("docs/a.md", 3, "new line")),
                in_blob(
                    "2",
                    added("docs/a.md", 4, "++ looks like a header but is content")
                ),
                in_blob("2", added("docs/a.md", 12, "tail")),
                added("docs/new file.md", 1, "first"),
            ]
        );
    }

    #[test]
    fn parse_added_lines_skips_pure_renames_and_binary_files() {
        let diff = "diff --git a/docs/old.md b/docs/moved.md\n\
                    similarity index 100%\n\
                    rename from docs/old.md\n\
                    rename to docs/moved.md\n\
                    diff --git a/docs/logo.png b/docs/logo.png\n\
                    new file mode 100644\n\
                    index 0000000..1234567\n\
                    Binary files /dev/null and b/docs/logo.png differ\n\
                    diff --git a/docs/edit.md b/docs/renamed.md\n\
                    similarity index 80%\n\
                    rename from docs/edit.md\n\
                    rename to docs/renamed.md\n\
                    --- a/docs/edit.md\n\
                    +++ b/docs/renamed.md\n\
                    @@ -2 +2 @@\n\
                    -before\n\
                    +after\n";
        assert_eq!(
            parse_added_lines(diff).unwrap(),
            vec![added("docs/renamed.md", 2, "after")]
        );
    }

    // Codex EPC-017 review round 2, N1: a quoted name must decode to the
    // real path, and each patch carries its own blob id for classification.
    #[test]
    fn parse_added_lines_decodes_quoted_paths_and_keeps_blob_ids() {
        let diff = "diff --git \"a/docs/rel\\\"notes.md\" \"b/docs/rel\\\"notes.md\"\n\
                    new file mode 100644\n\
                    index 0000000000000000000000000000000000000000..abc123 100644\n\
                    --- /dev/null\n\
                    +++ \"b/docs/rel\\\"notes.md\"\n\
                    @@ -0,0 +1 @@\n\
                    +text\n\
                    diff --git a/docs/b.md b/docs/b.md\n\
                    --- a/docs/b.md\n\
                    +++ b/docs/b.md\n\
                    @@ -1 +1 @@\n\
                    -x\n\
                    +y\n";
        assert_eq!(
            parse_added_lines(diff).unwrap(),
            vec![
                in_blob("abc123", added("docs/rel\"notes.md", 1, "text")),
                // No `index` line in this patch: no stale id carries over.
                added("docs/b.md", 1, "y"),
            ]
        );
    }

    #[test]
    fn unquote_git_path_decodes_c_style_escapes() {
        assert_eq!(
            unquote_git_path("b/plain.md").as_deref(),
            Some("b/plain.md")
        );
        assert_eq!(
            unquote_git_path(r#""b/a\"b\\c\td""#).as_deref(),
            Some("b/a\"b\\c\td")
        );
        // Octal bytes rebuild UTF-8 when core.quotepath is on.
        assert_eq!(
            unquote_git_path(r#""b/x\342\200\224y""#).as_deref(),
            Some("b/x\u{2014}y")
        );
        assert_eq!(unquote_git_path(r#""b/bad\q""#), None);
        assert_eq!(unquote_git_path(r#""b/open"#), None);
        // Malformed quoting keeps the raw text instead of dropping lines.
        assert!(diff_path(r#""b/bad\q""#).is_err());
        assert_eq!(diff_path("b/ok.md\t").unwrap().as_deref(), Some("ok.md"));
    }

    #[test]
    fn index_new_blob_reads_the_new_side_id() {
        assert_eq!(index_new_blob("abc..def 100644").as_deref(), Some("def"));
        assert_eq!(index_new_blob("abc..def").as_deref(), Some("def"));
        assert_eq!(index_new_blob("abc,def..0123"), Some("0123".to_string()));
        assert_eq!(index_new_blob("garbage"), None);
    }

    #[test]
    fn hunk_header_defaults_counts_to_one() {
        assert_eq!(hunk_header("-3 +3,2 @@ ctx"), Some((1, 3, 2)));
        assert_eq!(hunk_header("-10,0 +12 @@"), Some((0, 12, 1)));
        assert_eq!(hunk_header("garbage"), None);
    }

    // -- PR-body structure --------------------------------------------------

    /// A body carrying every default-required section with real content.
    const FULL_BODY: &str = "## Summary\n\n- adds a thing\n\n## Changes\n\n- one change\n\n\
                             ## Testing\n\n- cargo test: 12 passed\n";

    /// The class of a range of regular files, as the one tree diff lists
    /// them, under the default project paths.
    fn class_of(files: Option<&[String]>) -> ChangeClass {
        let entries: Option<Vec<_>> = files.map(|files| {
            files
                .iter()
                .map(|path| change_class::RangeEntry {
                    path: codeflow_core::git::GitName::from_text(path),
                    old_mode: "100644".into(),
                    new_mode: "100644".into(),
                })
                .collect()
        });
        change_class::classify(entries.as_deref(), &ProjectPaths::default())
    }

    fn light_of(files: Option<&[String]>) -> bool {
        class_of(files).light
    }

    fn code_files() -> Vec<String> {
        vec!["src/main.rs".to_string()]
    }

    #[test]
    fn pr_structure_full_body_passes() {
        let v = evaluate_pr_structure(&git(), FULL_BODY, class_of(Some(&code_files())), true);
        assert!(v.is_empty(), "a complete body is clean: {v:?}");
    }

    #[test]
    fn pr_structure_missing_summary_blocks_where_the_project_sets_block() {
        let g = GitPolicy {
            pr_sections: PolicyLevel::Block,
            ..git()
        };
        let body = "## Changes\n\n- one change\n\n## Testing\n\n- ran the tests\n";
        let v = evaluate_pr_structure(&g, body, class_of(Some(&code_files())), true);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].rule, "git.pr_sections");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(v[0].message.contains("'## Summary'"), "{}", v[0].message);
        assert!(v[0].message.contains("missing"), "{}", v[0].message);
    }

    #[test]
    fn pr_structure_warn_level_warns_not_blocks() {
        // Warn is the default (operator decision of 2026-12-23).
        let v = evaluate_pr_structure(
            &git(),
            "## Changes\n\n- x\n\n## Testing\n\n- y\n",
            class_of(Some(&code_files())),
            true,
        );
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].level, PolicyLevel::Warn);
        assert!(!any_blocking(&v), "warn-level structure must not block");
    }

    #[test]
    fn pr_structure_off_skips_everything() {
        let g = GitPolicy {
            pr_sections: PolicyLevel::Off,
            ..git()
        };
        let bare = "no sections at all\n\n|  |  |\n";
        assert!(evaluate_pr_structure(&g, bare, class_of(Some(&code_files())), true).is_empty());
    }

    #[test]
    fn pr_structure_testing_required_only_for_code_ranges() {
        let body = "## Summary\n\n- docs fix\n\n## Changes\n\n- reword a guide\n";
        // Code in the range → Testing is required, and the finding says why.
        let v = evaluate_pr_structure(&git(), body, class_of(Some(&code_files())), true);
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(v[0].message.contains("'## Testing'"), "{}", v[0].message);
        assert!(v[0].message.contains("touches code"), "{}", v[0].message);
        // Docs-only range → Testing is not required.
        let docs = vec!["docs/guide.md".to_string(), "README.md".to_string()];
        assert!(evaluate_pr_structure(&git(), body, class_of(Some(&docs)), true).is_empty());
        // Unknown range (unresolved) is conservatively code.
        let v = evaluate_pr_structure(&git(), body, class_of(None), true);
        assert_eq!(v.len(), 1, "unknown range must require the code sections");
    }

    /// The shipped required list: a light range keeps only Summary and
    /// Changes of it (TSK-135 AC-1).
    fn shipped_git() -> GitPolicy {
        GitPolicy {
            pr_required_sections: vec![
                "Summary".into(),
                "Changes".into(),
                "Reviews".into(),
                "Release impact".into(),
            ],
            pr_release_impact: PolicyLevel::Block,
            ..GitPolicy::default()
        }
    }

    const LIGHT_BODY: &str = "## Summary\n\n- reword a guide\n\n## Changes\n\n- docs/guide.md\n";

    #[test]
    fn a_light_range_needs_only_summary_and_changes() {
        for files in [
            vec!["docs/guide.md".to_string()],
            vec!["project-management/tasks/TSK-001.md".to_string()],
            vec![
                "docs/plan/v2/plan.md".to_string(),
                "docs/guide.md".to_string(),
            ],
        ] {
            let v =
                evaluate_pr_structure(&shipped_git(), LIGHT_BODY, class_of(Some(&files)), false);
            assert!(v.is_empty(), "{files:?}: {v:?}");
            let v = evaluate_pr_structure(
                &shipped_git(),
                "## Summary\n\n- x\n",
                class_of(Some(&files)),
                false,
            );
            assert_eq!(v.len(), 1, "{v:?}");
            assert!(v[0].message.contains("'## Changes'"), "{}", v[0].message);
        }
        // A code range is unchanged: every configured section plus Testing.
        let v = evaluate_pr_structure(
            &shipped_git(),
            LIGHT_BODY,
            class_of(Some(&code_files())),
            true,
        );
        let named: Vec<_> = v.iter().map(|x| x.message.as_str()).collect();
        for section in ["Reviews", "Release impact", "Testing"] {
            assert!(
                named.iter().any(|m| m.contains(&format!("'## {section}'"))),
                "{section}: {named:?}"
            );
        }
        // One code path makes the whole range code.
        let mixed = vec!["docs/guide.md".to_string(), "src/lib.rs".to_string()];
        assert!(!light_of(Some(&mixed)));
        // Only Markdown under docs/ or project-management/ is light: a plan
        // in another format, a root README and the record templates are not.
        for path in [
            "docs/plan/v2/plan.json",
            "README.md",
            "project-management/templates/spec.md",
        ] {
            assert!(!light_of(Some(&[path.to_string()])), "{path}");
        }
    }

    #[test]
    fn a_light_range_keeps_the_projects_own_required_list_and_mapping() {
        // A project that dropped Changes is not asked for it.
        let g = GitPolicy {
            pr_required_sections: vec!["Summary".into(), "Reviews".into()],
            ..shipped_git()
        };
        let docs = vec!["docs/guide.md".to_string()];
        assert!(
            evaluate_pr_structure(&g, "## Summary\n\n- x\n", class_of(Some(&docs)), true)
                .is_empty()
        );
        // An accepted mapping checks the template's own headings.
        let mapping = codeflow_core::hooks::policy::PrSectionMapping {
            state: codeflow_core::hooks::policy::MappingState::Accepted,
            headings: [("Summary".to_string(), "What".to_string())].into(),
            decided: "2026-09-27".into(),
        };
        let mapped = GitPolicy {
            pr_required_sections: vec!["What".into(), "Changes".into(), "Reviews".into()],
            pr_section_mapping: Some(mapping),
            ..shipped_git()
        };
        let body = "## What\n\n- reword\n\n## Changes\n\n- docs/guide.md\n";
        let v = evaluate_pr_structure(&mapped, body, class_of(Some(&docs)), true);
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn a_light_range_reads_an_absent_release_impact_as_none() {
        let docs = vec!["docs/guide.md".to_string()];
        let release = |body: &str, files: &[String], breaking: bool| {
            evaluate_pr_checks(&shipped_git(), body, class_of(Some(files)), breaking, false)
                .into_iter()
                .filter(|t| t.violation.rule == "git.pr_release_impact")
                .count()
        };
        assert_eq!(release(LIGHT_BODY, &docs, false), 0);
        // Code on an unprotected line also has optional release impact.
        assert_eq!(release(LIGHT_BODY, &code_files(), false), 0);
        // A breaking commit is never read as no impact.
        assert_eq!(release(LIGHT_BODY, &docs, true), 1);
        // A section that is present is still checked.
        let declared = format!("{LIGHT_BODY}\n## Release impact\n\n- Impact: sometimes\n");
        assert!(release(&declared, &docs, false) > 0);
    }

    #[test]
    fn pr_structure_empty_section_counts_as_missing() {
        // Summary exists but holds only the template's comment and bare bullet.
        let body = "## Summary\n\n<!-- 2-4 bullets, plain words -->\n\n-\n\n\
                    ## Changes\n\n- one change\n\n## Testing\n\n- ran it\n";
        let v = evaluate_pr_structure(&git(), body, class_of(Some(&code_files())), true);
        assert_eq!(v.len(), 1, "{v:?}");
        assert!(
            v[0].message.contains("present but empty"),
            "{}",
            v[0].message
        );
        assert!(v[0].message.contains("'## Summary'"), "{}", v[0].message);
    }

    #[test]
    fn pr_structure_headings_match_case_insensitive_at_depth_2_or_3() {
        let body = "### summary\n\n- x\n\n## CHANGES\n\n- y\n\n## Testing\n\n- z\n";
        assert!(
            evaluate_pr_structure(&git(), body, class_of(Some(&code_files())), true).is_empty()
        );
        // Depth 4 is not a section heading; depth 1 is a title, not a section.
        let body = "#### Summary\n\n- x\n\n# Changes\n\n- y\n\n## Testing\n\n- z\n";
        let v = evaluate_pr_structure(&git(), body, class_of(Some(&code_files())), true);
        assert_eq!(v.len(), 2, "{v:?}");
    }

    #[test]
    fn pr_structure_placeholders_warn_never_block() {
        let body = format!(
            "{FULL_BODY}\n```text\n(paste the real test summary output here)\n```\n\n\
             | Metric | This PR |\n|---|---|\n|  |  |\n\n- Impact: none | patch | minor | major\n- Breaking: yes | no\n"
        );
        let v = evaluate_pr_structure(&git(), &body, class_of(Some(&code_files())), true);
        assert_eq!(v.len(), 4, "{v:?}");
        assert!(v.iter().all(|x| x.level == PolicyLevel::Warn));
        assert!(!any_blocking(&v), "placeholders must never block");
        assert!(v.iter().all(|x| x.rule == "git.pr_sections"));
        // Each finding names its line and what the remnant is.
        assert!(
            v.iter().any(|x| x.message.contains("paste-your-output")),
            "{v:?}"
        );
        assert!(v.iter().any(|x| x.message.contains("empty cells")), "{v:?}");
        assert!(
            v.iter()
                .filter(|x| x.message.contains("unresolved template alternatives"))
                .count()
                == 2,
            "{v:?}"
        );
        assert!(v.iter().all(|x| x.message.contains("line ")), "{v:?}");
    }

    #[test]
    fn unresolved_release_and_migration_template_alternatives_warn() {
        for field in [
            "- Impact: `none | patch | minor | major`",
            "- Breaking: `yes | no`",
            "- Migration: `none`, steps, or \"see Breaking change\"",
        ] {
            let findings = evaluate_pr_structure(
                &git(),
                &format!("{FULL_BODY}\n{field}"),
                class_of(Some(&code_files())),
                true,
            );
            assert_eq!(findings.len(), 1, "{field}: {findings:?}");
            assert_eq!(findings[0].level, PolicyLevel::Warn);
            assert!(findings[0]
                .message
                .contains("unresolved template alternatives"));
        }
        assert!(find_placeholders("- Impact: minor\n- Breaking: no\n- Migration: none").is_empty());
    }

    #[test]
    fn obsolete_template_placeholders_are_not_remnants() {
        assert!(find_placeholders("- CAP-\n- EPC-\n<revision> <command> <steps>").is_empty());
    }

    #[test]
    fn pr_template_comments_hide_remnants_without_shifting_line_numbers() {
        let body = "<!--\n- Impact: none | patch | minor | major\n-->\n- Breaking: yes | no\n";
        let findings = find_placeholders(&strip_html_comments(body, true));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].0, 4);
        assert_eq!(
            findings[0].1,
            "unresolved template alternatives or placeholders"
        );
    }

    #[test]
    fn pr_structure_table_separator_and_filled_rows_are_not_remnants() {
        let body = format!("{FULL_BODY}\n| Test | What it pins |\n|---|---|\n| a | b |\n");
        assert!(
            evaluate_pr_structure(&git(), &body, class_of(Some(&code_files())), true).is_empty()
        );
    }

    #[test]
    fn docs_only_path_classification() {
        let docs = |p: &str| is_docs_path(p);
        assert!(docs("README.md"));
        assert!(docs("notes.txt"));
        assert!(docs("LICENSE-MIT"));
        assert!(docs("docs/img/arch.png"));
        assert!(docs(".github/ISSUE_TEMPLATE/bug.yml"));
        assert!(docs(".github/pull_request_template.md"));
        // Code, config, CI yml, Cargo.*, src — all code.
        assert!(!docs("src/lib.rs"));
        assert!(!docs("Cargo.toml"));
        assert!(!docs(".github/workflows/ci.yml"));
        assert!(!docs(".github/dependabot.yml"));
        for executable in [
            "docs/examples/install.sh",
            "docs/site.config.ts",
            "docs/view.html",
            "docs/diagram.svg",
            "docs/.claude/settings.json",
            "LICENSE.rs",
            ".github/pull_request_template.sh",
            ".github/ISSUE_TEMPLATE/helper.py",
        ] {
            assert!(!docs(executable), "executable path: {executable}");
        }
        // Unknown or empty ranges are conservatively code.
        assert!(!light_of(None));
        assert!(!light_of(Some(&[])));
        assert!(light_of(Some(&["docs/a.md".to_string()])));
    }

    #[test]
    fn instruction_and_shipped_markdown_requires_code_evidence() {
        for path in [
            "assets/base/agents/skills/cf-plan/SKILL.md",
            "assets/base/README.md",
            ".agents/skills/cf-plan/SKILL.md",
            ".claude/agents/reviewer.md",
            ".codeflow/.baseline/AGENTS.md",
            "AGENTS.md",
            "CLAUDE.md",
            "packages/web/AGENTS.md",
            "packages/web/.claude/agents/review.md",
            ".codex/instructions.md",
            ".grok/instructions.md",
            "custom-agent/skills/explain/SKILL.md",
        ] {
            let files = vec![path.to_string()];
            assert!(!light_of(Some(&files)), "behavioral contract: {path}");
            let violations = evaluate_pr_structure(
                &git(),
                "## Summary\nChange guidance\n",
                class_of(Some(&files)),
                true,
            );
            assert!(
                violations.iter().any(|v| v.message.contains("Testing")),
                "missing evidence requirement: {path}"
            );
        }
        assert!(is_docs_path("docs/assets/overview.md"));
        assert!(is_docs_path("assets-guide.md"));
        // A path is an exact name: a carriage return is part of its extension.
        assert!(!is_docs_path("README.md\r"));
    }

    // -- range detection --------------------------------------------------

    fn env_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| (*v).to_string())
        }
    }

    /// The default policy's protected branches, as `run()` passes them.
    fn protected() -> Vec<String> {
        GitPolicy::default().protected_branches
    }

    #[test]
    fn detect_range_gitlab() {
        let r = detect_range(
            env_from(&[
                ("CI_MERGE_REQUEST_DIFF_BASE_SHA", "abc123"),
                ("CI_COMMIT_SHA", "def456"),
            ]),
            &protected(),
        );
        assert_eq!(r.base_candidates, vec!["abc123"]);
        assert_eq!(r.head, "def456");
        assert_eq!(r.head_source, "CI_COMMIT_SHA");
        assert!(r.source.to_string().contains("GitLab"));
    }

    #[test]
    fn detect_range_bitbucket() {
        let r = detect_range(
            env_from(&[
                ("BITBUCKET_PR_DESTINATION_COMMIT", "dest99"),
                ("BITBUCKET_COMMIT", "head99"),
            ]),
            &protected(),
        );
        assert_eq!(r.base_candidates, vec!["dest99"]);
        assert_eq!(r.head, "head99");
        assert_eq!(r.head_source, "BITBUCKET_COMMIT");
        assert!(r.source.to_string().contains("Bitbucket"));
    }

    #[test]
    fn detect_range_github() {
        let r = detect_range(env_from(&[("GITHUB_BASE_REF", "main")]), &protected());
        assert_eq!(
            r.base_candidates,
            vec!["refs/remotes/origin/main", "refs/heads/main"]
        );
        assert_eq!(r.head, "HEAD");
        assert!(r.source.to_string().contains("GitHub"));
    }

    #[test]
    fn detect_range_env_default_branch() {
        // CODEFLOW_DEFAULT_BRANCH is the explicit escape hatch for hosts with
        // no recognized CI variables (documented in ci-generic.sh).
        let r = detect_range(
            env_from(&[("CODEFLOW_DEFAULT_BRANCH", "trunk")]),
            &protected(),
        );
        assert_eq!(
            r.base_candidates,
            vec!["refs/remotes/origin/trunk", "refs/heads/trunk"]
        );
        assert_eq!(r.head, "HEAD");
        assert!(r.source.to_string().contains("CODEFLOW_DEFAULT_BRANCH"));
    }

    #[test]
    fn detect_range_reads_branch_variables_by_git_branch_name_rules() {
        // TSK-398, Codex review F2 and F3: the variables are author or host
        // input, so a value that breaks Git's branch-name rules is ignored,
        // and a valid one is read by exact ref as written, never rewritten.
        for key in ["GITHUB_BASE_REF", "CODEFLOW_DEFAULT_BRANCH"] {
            for value in [
                "main~1",
                "main@{0}",
                "main ",
                " main",
                "main\t",
                "-main",
                "main.lock",
                "main/",
                "a..b",
                "ma:in",
                "ma?in",
                "ma*in",
                "ma[in",
                "ma\\in",
                "HEAD",
                ".main",
                "a//b",
            ] {
                let r = detect_range(env_from(&[(key, value)]), &protected());
                assert!(
                    matches!(r.source, RangeSource::ProtectedBranches),
                    "{key}={value:?}: {}",
                    r.source
                );
                assert_eq!(r.base_candidates[0], "refs/remotes/origin/main");
            }
            let both = |name: &str| {
                vec![
                    format!("refs/remotes/origin/{name}"),
                    format!("refs/heads/{name}"),
                ]
            };
            let exact = |name: &str| vec![name.to_string()];
            for (value, expected) in [
                ("main", both("main")),
                ("release@2026", both("release@2026")),
                ("deadbeef", both("deadbeef")),
                ("@", both("@")),
                ("Origin/main", both("Origin/main")),
                ("origin/main", exact("refs/remotes/origin/main")),
                ("refs/heads/main", exact("refs/heads/main")),
                ("refs/heads/origin/main", exact("refs/heads/origin/main")),
                (
                    "refs/remotes/upstream/main",
                    exact("refs/remotes/upstream/main"),
                ),
                (
                    "refs/remotes/origin/origin/main",
                    exact("refs/remotes/origin/origin/main"),
                ),
                (
                    "refs/heads/refs/heads/origin/main",
                    exact("refs/heads/refs/heads/origin/main"),
                ),
            ] {
                let r = detect_range(env_from(&[(key, value)]), &protected());
                assert!(
                    !matches!(r.source, RangeSource::ProtectedBranches),
                    "{key}={value}: {}",
                    r.source
                );
                assert_eq!(r.base_candidates, expected, "{key}={value}");
            }
        }
        // Codex review 02: GitHub, GitLab and Bitbucket keep every valid
        // target name, `@` included.
        for key in [
            "GITHUB_BASE_REF",
            "CI_MERGE_REQUEST_TARGET_BRANCH_NAME",
            "BITBUCKET_PR_DESTINATION_BRANCH",
        ] {
            for (value, expected) in [
                ("main~1", None),
                ("main", Some("main")),
                ("release@2026", Some("release@2026")),
                ("deadbeef", Some("deadbeef")),
                ("@", Some("@")),
            ] {
                assert_eq!(
                    detect_target(env_from(&[(key, value)])).as_deref(),
                    expected,
                    "{key}={value}"
                );
            }
        }
    }

    /// Codex review 02: the predicate agrees with Git's own verdict, asked of
    /// `git check-ref-format --branch`, on every case of this corpus. The one
    /// intended difference is `@{-N}`, which Git expands to the name of an
    /// earlier checkout: codeflow never rewrites a base name, so it is refused.
    #[test]
    fn branch_name_rules_agree_with_git_check_ref_format() {
        let corpus = [
            "main",
            "@",
            "@@",
            "a@b",
            "a@",
            "x/@",
            "release@2026",
            "deadbeef",
            "HEAD",
            "x/HEAD",
            "refs/heads/HEAD",
            "-x",
            "a.lock",
            "a.lock/b",
            ".lock",
            "lock",
            "a/.b",
            "a/b.",
            "a.",
            ".a",
            "a//b",
            "/a",
            "a/",
            "a..b",
            "foo..",
            "a@{b",
            "a b",
            "a\tb",
            "a:b",
            "a~b",
            "a^b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "a{b",
            "a}b",
            "\u{e9}",
            "Origin/main",
            "origin/main",
            "refs/remotes/upstream/main",
            "a.lock.",
        ];
        let mut disagree = Vec::new();
        for value in corpus {
            let out = codeflow_core::git::command()
                .args(["check-ref-format", "--branch", value])
                .output()
                .unwrap();
            if out.status.success() != is_branch_name(value) {
                disagree.push(format!("{value:?}: git {}", out.status.success()));
            }
        }
        assert!(disagree.is_empty(), "{}", disagree.join("\n"));
        assert!(!is_branch_name("@{-1}"));
    }

    #[test]
    fn detect_range_fallback_tries_policy_protected_branches() {
        // The terminal fallback covers a master-default repo too: every
        // literal protected branch is a candidate, not just main.
        let r = detect_range(env_from(&[]), &protected());
        assert_eq!(
            r.base_candidates,
            vec![
                "refs/remotes/origin/main",
                "refs/heads/main",
                "refs/remotes/origin/master",
                "refs/heads/master"
            ]
        );
        assert_eq!(r.head, "HEAD");
        assert!(r.source.to_string().contains("fallback"));
    }

    #[test]
    fn detect_range_fallback_skips_protected_globs() {
        // A glob cannot name a ref; only literal branches become candidates.
        let prot = vec!["main".to_string(), "release/*".to_string()];
        let r = detect_range(env_from(&[]), &prot);
        assert_eq!(
            r.base_candidates,
            vec!["refs/remotes/origin/main", "refs/heads/main"]
        );
    }

    #[test]
    fn detect_range_precedence_gitlab_over_github() {
        // A GitLab MR pipeline can also carry GITHUB_* if mirrored; the exact
        // base sha wins over the branch-name heuristic.
        let r = detect_range(
            env_from(&[
                ("CI_MERGE_REQUEST_DIFF_BASE_SHA", "gl-base"),
                ("GITHUB_BASE_REF", "main"),
            ]),
            &protected(),
        );
        assert_eq!(r.base_candidates, vec!["gl-base"]);
        assert_eq!(r.head_source, "checkout HEAD");
    }

    // -- branch detection -------------------------------------------------

    #[test]
    fn detect_branch_github_then_gitlab_then_bitbucket() {
        assert_eq!(
            detect_branch(env_from(&[("GITHUB_HEAD_REF", "feat/gh")])),
            Some(("feat/gh".to_string(), "GITHUB_HEAD_REF"))
        );
        assert_eq!(
            detect_branch(env_from(&[(
                "CI_MERGE_REQUEST_SOURCE_BRANCH_NAME",
                "feat/gl"
            )])),
            Some(("feat/gl".to_string(), "CI_MERGE_REQUEST_SOURCE_BRANCH_NAME"))
        );
        assert_eq!(
            detect_branch(env_from(&[("CI_COMMIT_REF_NAME", "feat/gl-branch")])),
            Some(("feat/gl-branch".to_string(), "CI_COMMIT_REF_NAME"))
        );
        assert_eq!(
            detect_branch(env_from(&[("BITBUCKET_BRANCH", "feat/bb")])),
            Some(("feat/bb".to_string(), "BITBUCKET_BRANCH"))
        );
        assert_eq!(detect_branch(env_from(&[])), None);
        assert_eq!(
            detect_branch(env_from(&[
                ("GITHUB_HEAD_REF", "feat/gh"),
                ("BITBUCKET_BRANCH", "feat/bb")
            ])),
            Some(("feat/gh".into(), "GITHUB_HEAD_REF"))
        );
    }

    // -- log parsing ------------------------------------------------------

    #[test]
    fn parse_log_splits_nul_records() {
        let stdout = "aaaa1111\nfeat: one\n\nbody one\n\0bbbb2222\nfix: two\n\0";
        let recs = parse_log(stdout);
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].sha, "aaaa1111");
        assert!(recs[0].message.starts_with("feat: one"));
        assert_eq!(recs[1].sha, "bbbb2222");
        assert!(recs[1].message.starts_with("fix: two"));
    }

    #[test]
    fn parse_log_empty_is_empty() {
        assert!(parse_log("").is_empty());
        assert!(parse_log("\0").is_empty());
    }

    /// One batched read gives each commit its own files: a root commit and
    /// an empty commit list none, a deletion and an unusual name are kept,
    /// and a file named like another commit's id stays a file.
    #[test]
    fn commit_files_reads_every_commit_in_one_batch() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let out = codeflow_core::git::command()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let write = |path: &str| {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, path).unwrap();
        };
        run(&["init", "-q", "-b", "main"]);
        write("a.md");
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "root"]);
        let root = run(&["rev-parse", "HEAD"]);
        write("d/b.md");
        write("sp ace.md");
        run(&["rm", "-q", "a.md"]);
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "one"]);
        let one = run(&["rev-parse", "HEAD"]);
        run(&["commit", "-q", "--allow-empty", "-m", "empty"]);
        let empty = run(&["rev-parse", "HEAD"]);
        write(&one);
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "named"]);
        let named = run(&["rev-parse", "HEAD"]);

        let files = commit_files(dir.path(), &[&named, &empty, &one, &root]).unwrap();
        assert_eq!(files.get(&named), Some(&vec![one.clone()]));
        assert_eq!(
            files.get(&one),
            Some(&vec![
                "a.md".to_string(),
                "d/b.md".to_string(),
                "sp ace.md".to_string()
            ])
        );
        assert_eq!(files.get(&empty), None);
        assert_eq!(files.get(&root), None);
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn short_sha_truncates() {
        assert_eq!(short("0123456789abcdef"), "01234567");
        assert_eq!(short("abc"), "abc");
    }

    // -- report: honest summary + exit codes -------------------------------

    fn block_violation() -> TaggedViolation {
        TaggedViolation {
            sha: Some("aaaa1111".to_string()),
            violation: Violation::new(
                "git.commit_format",
                PolicyLevel::Block,
                "bad subject".to_string(),
                codeflow_core::remedy::COMMIT_BLANK_LINE.remedy(),
            ),
        }
    }

    #[test]
    fn report_clean_all_ran_exits_zero() {
        assert_eq!(report(&[], &["commit", "branch-naming"], &[]), 0);
    }

    #[test]
    fn report_skipped_commit_checks_exits_two() {
        // A skipped commit check verified nothing — never a clean exit 0.
        assert_eq!(report(&[], &["branch-naming"], &["commit"]), 2);
    }

    #[test]
    fn report_skipped_branch_naming_alone_exits_zero() {
        // A detached-head run without a CI branch variable is legitimate; the
        // skip is named in the summary but is not fatal.
        assert_eq!(report(&[], &["commit"], &["branch-naming"]), 0);
    }

    #[test]
    fn report_blocking_violation_exits_one_even_when_skipped() {
        // A found violation outranks the incomplete-run signal.
        assert_eq!(
            report(&[block_violation()], &["branch-naming"], &["commit"]),
            1
        );
    }

    /// Run git in `dir`, with the host's configuration out of the way.
    #[cfg(unix)]
    fn run_git(dir: &std::path::Path, args: &[&std::ffi::OsStr], input: &[u8]) -> String {
        let mut command = codeflow_core::git::command();
        command
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com");
        let out = codeflow_core::git::output_with_input(&mut command, input).unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Stage `paths` (exact bytes, no file on disk) in the index of `dir`,
    /// which `git init` made.
    #[cfg(unix)]
    fn stage_paths(dir: &std::path::Path, paths: &[&[u8]]) {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;
        let blob = run_git(
            dir,
            &[
                OsStr::new("hash-object"),
                OsStr::new("-w"),
                OsStr::new("--stdin"),
            ],
            b"x",
        );
        for path in paths {
            let cacheinfo = format!("100644,{blob},");
            let mut arg = cacheinfo.into_bytes();
            arg.extend_from_slice(path);
            run_git(
                dir,
                &[
                    OsStr::new("update-index"),
                    OsStr::new("--add"),
                    OsStr::new("--cacheinfo"),
                    OsStr::from_bytes(&arg),
                ],
                b"",
            );
        }
    }

    /// A repository with `files` committed.
    #[cfg(unix)]
    fn repo_with_commit(dir: &std::path::Path, files: &[&[u8]]) -> String {
        use std::ffi::OsStr;
        run_git(dir, &[OsStr::new("init"), OsStr::new("--quiet")], b"");
        stage_paths(dir, files);
        run_git(
            dir,
            &[
                OsStr::new("commit"),
                OsStr::new("--quiet"),
                OsStr::new("-m"),
                OsStr::new("files"),
            ],
            b"",
        );
        run_git(dir, &[OsStr::new("rev-parse"), OsStr::new("HEAD")], b"")
    }

    /// Issue 79: the files a commit touches keep a path that is not valid
    /// UTF-8 as its own key, never as a lossy lookalike.
    #[cfg(unix)]
    #[test]
    fn commit_files_keep_a_path_that_is_not_utf8_apart() {
        use std::ffi::OsStr;
        let dir = tempfile::tempdir().unwrap();
        repo_with_commit(dir.path(), &[b"a"]);
        stage_paths(dir.path(), &[b"caf\xe9", "caf\u{fffd}".as_bytes()]);
        run_git(
            dir.path(),
            &[
                OsStr::new("commit"),
                OsStr::new("--quiet"),
                OsStr::new("-m"),
                OsStr::new("more"),
            ],
            b"",
        );
        let sha = run_git(
            dir.path(),
            &[OsStr::new("rev-parse"), OsStr::new("HEAD")],
            b"",
        );
        let files = commit_files(dir.path(), &[sha.as_str()]).unwrap();
        let listed = &files[&sha];
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert!(listed.contains(&"caf\u{fffd}".to_string()));
        assert!(listed.contains(&codeflow_core::git::GitName::from_bytes(b"caf\xe9").storage_key()));
    }

    fn blank_ci_args() -> CiArgs {
        CiArgs {
            base: None,
            head: None,
            branch: None,
            pr_body: None,
            pr_body_file: None,
            actor: "unknown".into(),
            baseline_from: None,
            policy_from: None,
            commits_from: None,
            run_level: None,
            blocking_rules_out: None,
            read_release_impact: false,
            into: None,
            destination: None,
            advertisement_stdin: false,
            line_tip: None,
            pushed_ref: None,
            step_timeout_seconds: None,
        }
    }

    #[test]
    fn resolve_step_timeout_precedence_and_fail_closed_validation() {
        let mut args = blank_ci_args();
        let mut env = BTreeMap::new();
        assert_eq!(
            resolve_step_timeout(&args, &env).unwrap(),
            Duration::from_secs(DEFAULT_STEP_TIMEOUT_SECONDS)
        );

        env.insert(STEP_TIMEOUT_ENV.into(), "45".into());
        assert_eq!(
            resolve_step_timeout(&args, &env).unwrap(),
            Duration::from_secs(45)
        );

        args.step_timeout_seconds = Some(15);
        assert_eq!(
            resolve_step_timeout(&args, &env).unwrap(),
            Duration::from_secs(15)
        );

        args.step_timeout_seconds = Some(0);
        let err = resolve_step_timeout(&args, &env).unwrap_err();
        assert!(err.contains("--step-timeout-seconds"), "{err}");

        args.step_timeout_seconds = None;
        for bad in ["0", "-1", "abc", ""] {
            env.insert(STEP_TIMEOUT_ENV.into(), bad.into());
            let err = resolve_step_timeout(&args, &env).unwrap_err();
            assert!(err.contains(STEP_TIMEOUT_ENV), "{bad}: {err}");
        }
    }

    #[test]
    fn step_timeout_violation_and_commit_range_timeout_fail_closed() {
        let v = step_timeout_violation(
            STEP_TIMEOUT_RULE,
            "path-policy",
            Some((12, 100)),
            Duration::from_millis(500),
            Duration::from_millis(250),
        );
        assert_eq!(v.level, PolicyLevel::Block);
        assert!(
            v.message.contains("step path-policy timed out"),
            "{}",
            v.message
        );
        assert!(
            v.message.contains("12/100 commits processed"),
            "{}",
            v.message
        );
        assert!(v.message.contains("0.50s"), "{}", v.message);
        assert!(v.message.contains("0.25s"), "{}", v.message);
        // Once the range is read, a timeout names its base and size. The
        // value is process-wide, so another test may have set it first.
        let _ = COMPARED_RANGE.set("base 0123abcd with head 4567ef01, 3671 commit(s)".into());
        let named = step_timeout_violation(
            STEP_TIMEOUT_RULE,
            "work-records",
            None,
            Duration::from_millis(500),
            Duration::from_millis(250),
        );
        assert!(
            named.message.contains("; it was comparing base ")
                && named.message.contains(" commit(s))"),
            "{}",
            named.message
        );
        let rendered = v.render("ci");
        assert!(rendered.contains("--step-timeout-seconds"), "{rendered}");
        assert!(codeflow_core::hooks::is_rule_id(STEP_TIMEOUT_RULE));

        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let out = codeflow_core::git::command()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "--quiet"]);
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        run(&["add", "a.txt"]);
        run(&["commit", "--quiet", "-m", "feat: add a"]);
        let base = run(&["rev-parse", "HEAD"]);
        std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        run(&["add", "b.txt"]);
        run(&["commit", "--quiet", "-m", "feat: add b"]);
        let head = run(&["rev-parse", "HEAD"]);
        let eval = evaluate_commit_range(
            dir.path(),
            &[base],
            &head,
            "test",
            &GitPolicy::default(),
            Duration::ZERO,
        );
        assert!(
            eval.timed_out.is_some(),
            "zero step timeout must fail closed during commit-range"
        );
        let (processed, total, _) = eval.timed_out.unwrap();
        assert_eq!(total, 1);
        assert!(processed <= total);
    }
}
