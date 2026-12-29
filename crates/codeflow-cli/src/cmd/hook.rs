//! `codeflow hook <git-guard|exec-guard|session-orient|prompt-reminder|session-summary|delegate-turn>` — the
//! Claude layer hooks, wired by the settings presets (charter §3.3).
//!
//! Exit-code contract:
//! - `git-guard`: 0 allow, 2 block (`PreToolUse` deny) with the violated rule
//!   and sanctioned path on stderr.
//! - `exec-guard`: 0 allow (or warn), 2 block — same `PreToolUse` shell
//!   contract, enforcing the `security` policy section (ADR-0008). Payload is
//!   parsed leniently so the same subcommand serves the Codex hooks engine.
//! - `session-orient`: the stable advisory entry, always 0, dispatched on the
//!   payload's `hook_event_name` (TSK-128). `SessionStart` (or no event
//!   named): the digest, plus the rule guidance block after a compaction, a
//!   resume or a fork. `UserPromptSubmit`: at most one rule line. Any other
//!   event: nothing. Harnesses wire both events to this one command, so an
//!   older binary that knows only this name still exits 0 on a prompt.
//! - `prompt-reminder`: the prompt line alone, always 0; a convenience for
//!   manual use, never wired into a harness.
//! - `session-summary`: always 0 — a failed summary must never fail the
//!   session (warn on stderr instead).
//! - `delegate-turn`: schema-v2 state mode handles the full lifecycle without
//!   tmux; legacy result mode preserves its existing terminal signal contract.

use super::shown;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;

use clap::{ArgGroup, Args};
use codeflow_core::hooks::{
    delegate_turn, edit_guard, exec_guard, git_guard, guidance, orient, other_checkout,
    session_summary,
};

// Large enough for the maximum decoded terminal message even when every byte
// uses JSON's longest escape, while still bounding allocation before parsing.
const MAX_SCHEMA_HOOK_INPUT_BYTES: usize = 32 * 1024 * 1024;

/// Which Claude-layer hook to run.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum HookName {
    /// `PreToolUse` (Bash/PowerShell): enforce policy.json git rules in-session.
    GitGuard,
    /// `PreToolUse` (Bash/PowerShell): enforce policy.json `security` rules (dangerous
    /// commands, privilege escalation). Harness-agnostic — also serves Codex.
    ExecGuard,
    /// Native file edits: refuse changes to enforcement paths.
    EditGuard,
    /// `SessionStart` and `UserPromptSubmit`: the advisory entry, dispatched
    /// on the payload's event (the digest and guidance, or one rule line).
    SessionOrient,
    /// The one advisory rule line for a prompt payload; not wired into any
    /// harness (the wired entry is `session-orient`).
    PromptReminder,
    /// `SessionEnd`: append the session record to the ledger.
    SessionSummary,
    /// `SessionStart`, `UserPromptSubmit`, `Stop` and `StopFailure`: with
    /// `--state-dir`, advance the schema-v2 delegate lifecycle (ready, armed
    /// prompt or task-notice continuation, terminal result); with `--result`,
    /// the legacy one-shot mode that records and signals a `Stop` or
    /// `StopFailure`.
    DelegateTurn,
}

#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("delegate_output")
        .args(["result", "state_dir"])
        .multiple(false)
))]
pub struct HookArgs {
    /// Required installed hook contract. Older binaries reject this flag.
    #[arg(long)]
    pub contract: Option<u32>,
    /// Hook to run (reads the Claude Code hook payload from stdin).
    #[arg(value_enum)]
    pub name: HookName,
    /// Unique task id for `delegate-turn` (1-64 safe ASCII characters).
    #[arg(long, value_name = "ID")]
    pub run_id: Option<String>,
    /// Absolute owner-only result path for legacy one-shot `delegate-turn`.
    #[arg(long, value_name = "FILE")]
    pub result: Option<PathBuf>,
    /// Absolute owner-only lifecycle directory for schema-v2 `delegate-turn`.
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
}

/// Run the hook; returns the process exit code.
#[must_use]
pub fn run(args: &HookArgs) -> i32 {
    if args.contract.is_some_and(|version| version != 3) {
        eprintln!(
            "codeflow: unsupported hook contract; {}; then codeflow update",
            codeflow_core::hooks::landed_policy::INSTALL
        );
        return 2;
    }
    let guard = match args.name {
        HookName::GitGuard => Some("git-guard"),
        HookName::ExecGuard => Some("exec-guard"),
        HookName::EditGuard => Some("edit-guard"),
        _ => None,
    };
    let deadline = match guard {
        Some(guard) => match arm_guard_deadline(guard) {
            Ok(deadline) => Some(deadline),
            Err(error) => {
                eprintln!(
                    "codeflow {guard}: cannot start the guard's deadline ({error}); refusing",
                    error = shown(&error)
                );
                return 2;
            }
        },
        None => None,
    };
    let stdin = if matches!(args.name, HookName::DelegateTurn) && args.state_dir.is_some() {
        match read_bounded_utf8(std::io::stdin(), MAX_SCHEMA_HOOK_INPUT_BYTES) {
            Ok(stdin) => stdin,
            Err(error) => {
                // A schema-v2 input that cannot be inspected must not advance
                // the harness or the lifecycle. Exit 2 is the fail-closed hook
                // outcome; terminal callers recover through the bounded waiter.
                eprintln!("codeflow delegate-turn: {error}", error = shown(&error));
                return 2;
            }
        }
    } else {
        let mut stdin = String::new();
        if let Err(error) = std::io::stdin().read_to_string(&mut stdin) {
            eprintln!(
                "codeflow hook: cannot read hook input: {error}",
                error = shown(&error)
            );
            return 2;
        }
        stdin
    };

    let code = match args.name {
        HookName::GitGuard => git_guard(&stdin),
        HookName::ExecGuard => exec_guard(&stdin),
        HookName::EditGuard => edit_guard(&stdin),
        HookName::SessionOrient => session_orient(&stdin),
        HookName::PromptReminder => prompt_reminder(&stdin),
        HookName::SessionSummary => session_summary(&stdin),
        HookName::DelegateTurn => delegate_turn(args, &stdin),
    };
    deadline.map_or(code, |deadline| deadline.exit_code(code))
}

/// Refuse on the guard's own clock (TSK-1082). A harness that times a
/// guard out lets the tool call through in Grok and Codex, and in Claude
/// without `onFailure`, so a guard that has not decided within
/// [`GUARD_DEADLINE_SECS`](codeflow_core::hooks::guard_deadline::GUARD_DEADLINE_SECS),
/// inside the shipped hook timeout, ends its own process with exit 2 and a
/// reason on stderr, which every harness reads as a block. The thread
/// starts before the payload is read, so a stalled stdin counts too; a
/// guard that decides in time exits first and the thread dies with it.
fn arm_guard_deadline(guard: &'static str) -> std::io::Result<GuardDeadline> {
    use codeflow_core::hooks::guard_deadline::GUARD_DEADLINE_SECS;
    let answer = FinalAnswer::default();
    let deadline = answer.clone();
    let refusing = std::thread::Builder::new()
        .name("guard-deadline".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(GUARD_DEADLINE_SECS));
            deadline.refuse(|| refuse_at_the_deadline(guard));
        })?;
    Ok(GuardDeadline { answer, refusing })
}

/// Write why the guard refuses and end the process with exit 2.
fn refuse_at_the_deadline(guard: &str) {
    use codeflow_core::hooks::guard_deadline::GUARD_DEADLINE_SECS;
    let finding = codeflow_core::remedy::Finding::new(
        format!(
            "BLOCKED: the guard reached no decision within {GUARD_DEADLINE_SECS} seconds, so it cannot show the call is allowed; refusing"
        ),
        codeflow_core::remedy::GUARD_DEADLINE.remedy(),
    );
    let line = format!("{}\n", finding.line(&format!("codeflow {guard}"), "error"));
    // The reason goes out without std's stderr lock, which the main
    // thread may hold, and the exit never waits on it for longer than
    // REFUSAL_WRITE_WAIT: a stderr pipe nobody reads blocks a raw
    // write too, and the exit has to come first.
    write_within(
        line.into_bytes(),
        REFUSAL_WRITE_WAIT,
        |bytes| {
            let _ = write_stderr_unlocked(bytes);
        },
        Receiver::recv_timeout,
    );
    // A Git child the guard waits for would outlive it. Kept to the
    // exit, so no thread takes the killed child for an answer.
    let _ended = codeflow_core::git::running::end_all();
    std::process::exit(2);
}

/// The armed deadline of a guard: its thread, and the answer it shares with
/// the evaluation.
struct GuardDeadline {
    answer: FinalAnswer,
    refusing: std::thread::JoinHandle<()>,
}

impl GuardDeadline {
    /// The guard's exit code, once its evaluation came to `code`. After the
    /// deadline this waits for its thread, which writes the reason and ends
    /// the process. That wait is bounded: the thread gives its writing
    /// [`REFUSAL_WRITE_WAIT`] and the Git children a tenth of a second.
    fn exit_code(self, code: i32) -> i32 {
        self.answer.evaluated(code, || {
            let _ = self.refusing.join();
        })
    }
}

/// The one answer of a guard. The evaluation and the deadline both ask for
/// it, and only the first gets it: a guard that has begun to refuse never
/// ends with an answer that lets the call through.
#[derive(Clone, Default)]
struct FinalAnswer(Arc<AtomicBool>);

impl FinalAnswer {
    /// Whether the caller is the first to answer.
    fn claim(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    /// The deadline's side: `refuse`, unless the evaluation has answered.
    fn refuse(&self, refuse: impl FnOnce()) {
        if self.claim() {
            refuse();
        }
    }

    /// The evaluation's side: its own `code`, or the refusal's 2 when the
    /// deadline was first. `refused` then waits for the end of the refusal,
    /// and the 2 stands even if the refusing thread stopped before it.
    fn evaluated(&self, code: i32, refused: impl FnOnce()) -> i32 {
        if self.claim() {
            return code;
        }
        refused();
        2
    }
}

/// How long the deadline's refusal waits for its reason to be written
/// before it exits 2 regardless.
const REFUSAL_WRITE_WAIT: std::time::Duration =
    std::time::Duration::from_secs(codeflow_core::hooks::guard_deadline::GUARD_REFUSAL_WRITE_SECS);

/// Run `write` on its own thread and wait at most `wait` for it to finish;
/// whether it finished in time. A write that blocks keeps its thread, which
/// the process exit ends. `receive` does the waiting: the channel's own
/// `recv_timeout`, or a test's, which sees the wait it is asked for.
fn write_within(
    bytes: Vec<u8>,
    wait: std::time::Duration,
    write: impl FnOnce(&[u8]) + Send + 'static,
    receive: impl FnOnce(&Receiver<()>, std::time::Duration) -> Result<(), RecvTimeoutError>,
) -> bool {
    let (done, finished) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new()
        .name("guard-deadline-write".into())
        .spawn(move || {
            write(&bytes);
            let _ = done.send(());
        });
    started.is_ok() && receive(&finished, wait).is_ok()
}

/// Write to the process's stderr through a duplicate of its descriptor or
/// handle, which never takes the lock `std::io::stderr()` writes hold.
fn write_stderr_unlocked(bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    let owned = {
        use std::os::fd::AsFd as _;
        std::io::stderr().as_fd().try_clone_to_owned()?
    };
    #[cfg(windows)]
    let owned = {
        use std::os::windows::io::AsHandle as _;
        std::io::stderr().as_handle().try_clone_to_owned()?
    };
    let mut file = std::fs::File::from(owned);
    file.write_all(bytes)?;
    file.flush()
}

/// The advisory entry: dispatch on the payload's event. Output writes do not
/// panic, so a closed stdout does not fail the session. Unreadable repository
/// state is reported as a nonzero result. The guards never pass through here.
fn session_orient(stdin: &str) -> i32 {
    match guidance::payload_event(stdin) {
        guidance::HookEvent::SessionStart => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
            let root = match super::project_root(&cwd) {
                Ok(root) => root,
                Err(error) => {
                    eprintln!(
                        "codeflow: cannot read project root: {error}",
                        error = shown(&error)
                    );
                    return 2;
                }
            };
            let digest = orient::generate(&root);
            let mut out = std::io::stdout();
            // The digest quotes branch names and record text: a block, each
            // line written under the sink rule (TSK-388).
            let _ = out.write_all(digest.as_str().as_bytes());
            // The digest's own off-switch also silences the guidance block.
            if !digest.is_empty() {
                let source = guidance::payload_source(stdin).unwrap_or_default();
                if let Some(block) = guidance::session_guidance(&root, &source) {
                    let _ = out.write_all(b"\n");
                    let _ = out.write_all(block.as_str().as_bytes());
                }
            }
            let _ = out.flush();
        }
        guidance::HookEvent::PromptSubmit => return prompt_reminder(stdin),
        guidance::HookEvent::Other(_) => {}
    }
    0
}

/// Write the prompt's one rule line, if any; a write error is dropped.
fn prompt_reminder(stdin: &str) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
    if let Some(line) = guidance::prompt_reminder(
        &match super::project_root(&cwd) {
            Ok(root) => root,
            Err(error) => {
                eprintln!(
                    "codeflow: cannot read project root: {error}",
                    error = shown(&error)
                );
                return 2;
            }
        },
        stdin,
    ) {
        let mut out = std::io::stdout();
        let _ = term_writeln!(out, "{line}");
        let _ = out.flush();
    }
    0
}

fn read_bounded_utf8(reader: impl Read, max_bytes: usize) -> Result<String, &'static str> {
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
    reader
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read schema-v2 hook payload")?;
    if bytes.len() > max_bytes {
        return Err("schema-v2 hook payload exceeds the 32 MiB input limit");
    }
    String::from_utf8(bytes).map_err(|_| "schema-v2 hook payload is not valid UTF-8")
}

fn delegate_turn(args: &HookArgs, stdin: &str) -> i32 {
    let Some(run_id) = args.run_id.clone() else {
        eprintln!("codeflow delegate-turn: --run-id is required");
        return 1;
    };
    match (&args.result, &args.state_dir) {
        (Some(result), None) => {
            let config = delegate_turn::TurnConfig {
                run_id,
                result: result.clone(),
            };
            match delegate_turn::record_and_signal(&config, stdin) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("codeflow delegate-turn: {error}", error = shown(&error));
                    1
                }
            }
        }
        (None, Some(state_dir)) => {
            match codeflow_core::delegate::handle_hook(&run_id, state_dir, stdin) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("codeflow delegate-turn: {error}", error = shown(&error));
                    if codeflow_core::delegate::is_prompt_submission(stdin) {
                        2
                    } else {
                        1
                    }
                }
            }
        }
        _ => {
            eprintln!(
                "codeflow delegate-turn: --result is required unless --state-dir is used; \
                 exactly one must be provided"
            );
            1
        }
    }
}

// Quoted or escaped words use the established POSIX grammar only when the
// tool proves that grammar. Portable literal words also permit recovery in
// other shells; repository validation still proves a force-removal target.
fn worktree_recovery(
    payload: &git_guard::HookPayload,
    command: &str,
    cwd: &std::path::Path,
) -> bool {
    let portable_literal = command
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " \t/._-:".contains(c));
    if !portable_literal && payload.tool_name != "Bash" {
        let Ok(shell) = std::env::var_os("SHELL")
            .map(std::ffi::OsString::into_string)
            .transpose()
        else {
            return false;
        };
        if !exec_guard::shell_is_posix(&payload.tool_name, shell.as_deref(), cfg!(unix)) {
            return false;
        }
    }
    codeflow_core::hooks::repo::worktree_recovery(command, cwd)
}

fn inspect_discard(
    payload: &git_guard::HookPayload,
    command: &str,
    cwd: &std::path::Path,
    query: &git_guard::DiscardQuery<'_>,
) -> Result<Option<String>, String> {
    // Policy and command checks still run. Only the discard-state probe
    // accepts a registered absent tree, with the original shell grammar.
    if query.target.is_none()
        && matches!(
            query.intent,
            codeflow_core::hooks::git_discard::Intent::ForceRemoveWorktree(_)
        )
        && worktree_recovery(payload, command, cwd)
    {
        return Ok(None);
    }
    if query.requires_absence {
        return Err(
            "literal worktree recovery requires a proven-absent checkout and known shell grammar"
                .into(),
        );
    }
    codeflow_core::hooks::git_discard::inspect(cwd, query.target, query.intent)
}

fn git_guard(stdin: &str) -> i32 {
    let _facts = edit_guard::RepoFactsScope::enter();
    let payload = match git_guard::HookPayload::parse(stdin) {
        Ok(p) => p,
        Err(e) => {
            let finding = payload_finding("git-guard", &e);
            eprintln!("{}", finding.line("codeflow git-guard", "error"));
            return 2;
        }
    };
    let Some(command) = payload.shell_command() else {
        return 0; // not a supported shell tool call
    };

    let cwd = payload
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| ".".into());
    let root = match super::project_root(&cwd) {
        Ok(root) => root,
        Err(error) => {
            if worktree_recovery(&payload, command, &cwd) {
                return 0;
            }
            eprintln!(
                "codeflow: cannot read project root: {error}",
                error = shown(&error)
            );
            return 2;
        }
    };
    let authority = match codeflow_core::hooks::landed_policy::load(&root) {
        Ok(value) => value,
        Err(error) => {
            if codeflow_core::hooks::ref_authority::recovery_fetch(command, &cwd) {
                return 0;
            }
            if unresolved_read_only(command, &cwd, &error) {
                return 0;
            }
            return authority_refusal(&error);
        }
    };
    let policy = &authority.policy;
    let repo_info = match codeflow_core::hooks::RepoInfo::discover(&root) {
        Ok(value) => value,
        Err(error) => return guard_refusal(&error),
    };
    let branch = repo_info
        .as_ref()
        .map(|info| info.branch.clone())
        .unwrap_or_default();
    // Whether non-ASCII ref names may alias here, probed once for this
    // invocation; outside a repository it stays undecided, failing closed.
    let _aliasing = repo_info.as_ref().map(|info| {
        codeflow_core::hooks::policy::NonAsciiAliasingScope::set(
            codeflow_core::hooks::repo::case_insensitive_git_dir(&info.common_dir),
        )
    });
    // The session's root checkout, when the command runs in one (TSK-165).
    let root_checkout = match codeflow_core::root_checkout::RootCheckout::at(&root, &policy.git) {
        Ok(value) => value,
        Err(error) => return guard_refusal(&error),
    };

    let lookup = gh_pr_base;
    // Resolve a retargeted repository (`-C`/`--git-dir`/`GIT_DIR`/`cd`) to its
    // branch and policy, so a git op is judged by the repository it targets,
    // not the session's (charter §6.1; TSK-112).
    let session_common = repo_info.map(|info| info.common_dir);
    let dir_cwd = cwd.clone();
    let dir_target = move |spec: &git_guard::Retarget<'_>| {
        git_guard::read_target(&dir_cwd, session_common.as_deref(), spec)
    };
    // Resolve a subcommand that is not a builtin through the alias it names,
    // as git reads it where the command runs (TSK-112).
    let alias_cwd = cwd.clone();
    let alias = move |query: &git_guard::AliasQuery<'_>| git_guard::read_alias(&alias_cwd, query);
    let branch_cwd = cwd.clone();
    let branch_name = move |target: Option<&git_guard::Retarget<'_>>, name: &str| {
        git_guard::read_branch_name(&branch_cwd, target, name)
    };
    let discard_cwd = cwd.clone();
    let discard = |query: &git_guard::DiscardQuery<'_>| {
        inspect_discard(&payload, command, &discard_cwd, query)
    };
    let ctx = git_guard::GuardContext {
        policy: &policy.git,
        current_branch: &branch,
        integrate_token: super::integrate_token_present(),
        pr_base_lookup: Some(&lookup),
        dir_target_lookup: Some(&dir_target),
        alias_lookup: Some(&alias),
        branch_lookup: Some(&branch_name),
        discard_lookup: Some(&discard),
        root_checkout: root_checkout.as_ref(),
    };
    let mut report = git_guard::evaluate_report_at(command, &ctx, &cwd);
    codeflow_core::hooks::copied_run::name_separate_calls(command, &cwd, &mut report.violations);
    if !report.violations.is_empty() {
        eprintln!("policy source: {}", authority.source);
    }
    grok_deny(
        &mut std::io::stdout(),
        stdin,
        "git-guard",
        &report.violations,
        &authority.source,
    );
    super::render_outcome("git-guard", &root, &report.violations, &report.notes, 2)
}

/// Read-only git passes while the policy authority cannot be resolved
/// (TSK-1104); the unresolved state is disclosed and nothing else is let by.
fn unresolved_read_only(command: &str, cwd: &std::path::Path, error: &str) -> bool {
    if !codeflow_core::hooks::ref_authority::read_only_git_runs_nothing(command, cwd) {
        return false;
    }
    eprintln!(
        "codeflow: policy authority unresolved, so only read-only git passes: {error}",
        error = shown(&error)
    );
    true
}

/// What both guards add to an authority refusal.
const READ_ONLY_STAYS: &str =
    "read-only git (status, log, diff, show, rev-parse and the like) stays allowed meanwhile when it runs no configured program";

/// The git-guard refusal for an unresolved policy authority: the error, and
/// the read-only git that stays allowed.
fn authority_refusal(error: &str) -> i32 {
    eprintln!(
        "codeflow git-guard: {error}; {READ_ONLY_STAYS}",
        error = shown(&error)
    );
    2
}

/// A git-guard refusal for an input it cannot read: the error, escaped.
fn guard_refusal(error: &dyn std::fmt::Display) -> i32 {
    eprintln!("codeflow git-guard: {}", shown(error));
    2
}

/// Grok shows only a hook's first stderr line as the reason it denied a
/// tool call, which here is the policy source line. For a Grok payload
/// (its `hookEventName` field) that the guard refuses, also write Grok's
/// deny decision on stdout carrying the whole refusal: each rule, its
/// sanctioned path and the policy source (TSK-215). Claude and Codex
/// payloads get nothing on stdout, as before.
fn grok_deny(
    out: &mut dyn Write,
    stdin: &str,
    plane: &str,
    violations: &[codeflow_core::hooks::Violation],
    source: &dyn std::fmt::Display,
) {
    if !codeflow_core::hooks::any_blocking(violations) {
        return;
    }
    let from_grok = serde_json::from_str::<serde_json::Value>(stdin)
        .ok()
        .is_some_and(|value| value.get("hookEventName").is_some());
    if !from_grok {
        return;
    }
    let mut reason: Vec<String> = violations.iter().map(|v| v.render(plane)).collect();
    reason.push(format!("policy source: {source}"));
    let decision = serde_json::json!({"decision": "deny", "reason": reason.join("\n")});
    let _ = term_writeln!(
        out,
        "{}",
        codeflow_core::git::display_json(&decision.to_string())
    );
    let _ = out.flush();
}

/// The refusal for a guard input it could not read. Guards exit with code 2
/// because an unread payload cannot establish that the operation is allowed.
fn payload_finding(guard: &str, error: &git_guard::PayloadError) -> codeflow_core::remedy::Finding {
    let remedy = codeflow_core::remedy::GUARD_PAYLOAD_MALFORMED
        .with(&[("guard", guard), ("path", HARNESS_HOOK_FILES)]);
    codeflow_core::remedy::Finding::new(
        format!("unreadable hook payload ({error}); refusing"),
        remedy,
    )
}

/// Where each harness wires the guards.
const HARNESS_HOOK_FILES: &str = "`.claude/settings.json`, `.codex/hooks.json` or `.grok/hooks/`";

/// `exec-guard` (`PreToolUse` Bash/PowerShell): run the dangerous/privilege security
/// modules against the command per the `security` policy section (ADR-0008).
///
/// Payload parsing reuses [`git_guard::HookPayload`], which is lenient by
/// construction (serde ignores extra harness fields and accepts Grok camelCase
/// aliases), so this one handler serves Claude, Codex, and Grok Build.
fn exec_guard(stdin: &str) -> i32 {
    exec_guard_to(stdin, &mut std::io::stdout(), &mut std::io::stderr())
}

/// What `codeflow hook exec-guard --contract 3` answers a payload under the
/// catastrophic-command floor alone, which no policy relaxes: the doctor's
/// grok guard canary (TSK-215). It runs the handler's own payload parsing,
/// Grok deny answer and refusal lines in this process, with its stdout and
/// stderr captured. Its inputs are fixed: it reads no policy file,
/// repository, working directory or environment and records no refusal,
/// so nothing around the doctor can change its answer. Nothing is spawned
/// or re-executed, so no executable swapped in on disk can answer for it.
#[must_use]
pub fn exec_guard_canary(stdin: &str) -> codeflow_core::doctor::CapturedRun {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = match shell_call(stdin, &mut err) {
        Ok(Some((_, command))) => {
            let violations = exec_guard::evaluate_floor(&command);
            exec_guard_answer(&mut out, &mut err, stdin, &violations, &FLOOR_SOURCE, None)
        }
        Ok(None) => 0,
        Err(_) => 2,
    };
    codeflow_core::doctor::CapturedRun {
        code: Some(code),
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    }
}

/// The policy source the canary names: the floor, with no policy read.
const FLOOR_SOURCE: &str = "the catastrophic-command floor, which no policy relaxes";

/// The payload and its shell command. A non-shell event is absent; unreadable
/// payload bytes are errors that the real guard and canary refuse.
fn shell_call(
    stdin: &str,
    err: &mut dyn Write,
) -> Result<Option<(git_guard::HookPayload, String)>, git_guard::PayloadError> {
    let payload = match git_guard::HookPayload::parse(stdin) {
        Ok(p) => p,
        Err(e) => {
            let finding = payload_finding("exec-guard", &e);
            let _ = term_writeln!(err, "{}", finding.line("codeflow exec-guard", "error"));
            return Err(e);
        }
    };
    let Some(command) = payload.shell_command().map(str::to_string) else {
        return Ok(None);
    };
    Ok(Some((payload, command)))
}

/// The exec-guard answer to `violations`: the policy source and Grok's deny
/// decision when it refuses, then the refusal lines, recorded in the
/// repository at `root` when there is one. Returns the exit code.
fn exec_guard_answer(
    out: &mut dyn Write,
    err: &mut dyn Write,
    stdin: &str,
    violations: &[codeflow_core::hooks::Violation],
    source: &dyn std::fmt::Display,
    root: Option<&std::path::Path>,
) -> i32 {
    if !violations.is_empty() {
        let _ = term_writeln!(err, "policy source: {source}");
    }
    grok_deny(out, stdin, "exec-guard", violations, source);
    super::render_outcome_to(err, "exec-guard", root, violations, &[], 2)
}

fn exec_guard_to(stdin: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let _facts = edit_guard::RepoFactsScope::enter();
    let (payload, command) = match shell_call(stdin, err) {
        Ok(Some(call)) => call,
        Ok(None) => return 0,
        Err(_) => return 2,
    };
    let command = command.as_str();

    let cwd = payload
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| ".".into());
    let root = match super::project_root(&cwd) {
        Ok(root) => root,
        Err(error) => {
            if worktree_recovery(&payload, command, &cwd) {
                return 0;
            }
            eprintln!(
                "codeflow: cannot read project root: {error}",
                error = shown(&error)
            );
            return 2;
        }
    };
    // Security levels use the same committed authority as the Git guard.
    let authority = match codeflow_core::hooks::landed_policy::load(&root) {
        Ok(value) => value,
        Err(error) => {
            if codeflow_core::hooks::ref_authority::recovery_fetch(command, &cwd) {
                return 0;
            }
            if unresolved_read_only(command, &cwd, &error) {
                return 0;
            }
            let _ = term_writeln!(
                err,
                "codeflow hook: {error}; {READ_ONLY_STAYS}",
                error = shown(&error)
            );
            return 2;
        }
    };
    let policy = &authority.policy;
    // Unreadable shell text is unproven; hook::run returns this refusal code.
    let Ok(shell) = std::env::var_os("SHELL")
        .map(std::ffi::OsString::into_string)
        .transpose()
    else {
        let _ = term_writeln!(err, "codeflow hook: cannot read SHELL as UTF-8");
        return 2;
    };
    // Which text rule judges this call (TSK-397): strict unless the policy
    // of the call's repository and of the session's project both choose
    // `relaxed` at the protected remote-tracking refs; a retry flag and
    // native Windows keep it strict.
    let host = codeflow_core::hooks::sandbox_state::Host::for_hook(&cwd, &root);
    let mut policy_reasons = Vec::new();
    policy_reasons.extend(codeflow_core::hooks::sandbox_state::policy_reason(
        &authority,
        "the project policy",
    ));
    if let Some(session) = host.session.as_deref() {
        if let Some(reason) = session_policy_reason(session, &root) {
            policy_reasons.push(reason);
        }
    }
    let outcome = codeflow_core::hooks::sandbox_state::outcome(
        &host,
        payload.tool_input.sandbox_retry(),
        &policy_reasons,
    );
    let violations = exec_guard::evaluate_call(
        command,
        exec_guard::shell_is_posix(&payload.tool_name, shell.as_deref(), cfg!(unix)),
        &policy.security,
        policy.git.hook_integrity,
        &cwd,
        &root,
        &outcome,
    );
    exec_guard_answer(out, err, stdin, &violations, &authority.source, Some(&root))
}

/// Why the session project's policy keeps a call made from `root` strict:
/// it does not choose `relaxed` at its protected remote-tracking refs, or it
/// cannot be read. `None` when the session project is the call's
/// repository, whose policy the caller already read, or when it chooses
/// `relaxed` there.
fn session_policy_reason(session: &std::path::Path, root: &std::path::Path) -> Option<String> {
    let session_root = match super::project_root(session) {
        Ok(session_root) => session_root,
        Err(error) => {
            return Some(format!(
            "the session project `{}` cannot be read ({}), so its `security.text_guard` is unknown",
            session.display(),
            shown(&error)
        ))
        }
    };
    if session_root == root {
        return None;
    }
    match codeflow_core::hooks::landed_policy::load(&session_root) {
        Ok(authority) => codeflow_core::hooks::sandbox_state::policy_reason(
            &authority,
            "the session project's policy",
        ),
        Err(error) => Some(format!(
            "the session project's policy at `{}` cannot be read ({}), so its `security.text_guard` is unknown",
            session_root.display(),
            shown(&error)
        )),
    }
}

fn edit_guard(stdin: &str) -> i32 {
    let _facts = edit_guard::RepoFactsScope::enter();
    let request = match edit_guard::parse_payload(stdin) {
        Ok(Some(request)) => request,
        Ok(None) => return 0,
        Err(error) => {
            eprintln!("codeflow edit-guard: git.hook_integrity: cannot inspect edit payload: {error}; the operator repairs the edit hook payload in {HARNESS_HOOK_FILES}", error = shown(&error));
            return 2;
        }
    };
    let cwd = request
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| ".".into());
    let root = match super::project_root(&cwd) {
        Ok(root) => root,
        Err(error) => {
            eprintln!(
                "codeflow: cannot read project root: {error}",
                error = shown(&error)
            );
            return 2;
        }
    };
    let authority = match codeflow_core::hooks::landed_policy::load(&root) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("codeflow hook: {error}", error = shown(&error));
            return 2;
        }
    };
    let policy = &authority.policy;
    // The home the shell guards read, a Git Bash `HOME` included; the
    // startup class adds any other home (TSK-242 review round 13).
    let Some(home) = codeflow_core::portable_path::user_home() else {
        eprintln!("codeflow edit-guard: git.hook_integrity: cannot resolve home; the operator repairs the hook process environment");
        return 2;
    };
    let repo = match codeflow_core::hooks::RepoInfo::discover(&root) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("codeflow edit-guard: {error}", error = shown(&error));
            return 2;
        }
    };
    let context = edit_guard::EditContext {
        cwd: &cwd,
        root: &root,
        home: &home,
        git_common_dir: repo.as_ref().map(|repo| repo.common_dir.as_path()),
        level: policy.git.hook_integrity,
    };
    let evaluated = edit_guard::evaluate(&request, &context).and_then(|mut findings| {
        findings.extend(other_checkout_findings(
            &request,
            &cwd,
            &root,
            &home,
            policy.git.other_checkout_writes,
        )?);
        Ok(findings)
    });
    match evaluated {
        Ok(findings) => {
            if !findings.is_empty() {
                eprintln!("policy source: {}", authority.source);
            }
            grok_deny(
                &mut std::io::stdout(),
                stdin,
                "edit-guard",
                &findings,
                &authority.source,
            );
            super::render_outcome("edit-guard", &root, &findings, &[], 2)
        }
        Err(error) => {
            eprintln!("codeflow edit-guard: git.hook_integrity: cannot inspect edit target: {error}; the operator inspects the named path before editing", error = shown(&error));
            2
        }
    }
}

/// The edits that land in another checkout of the session's repository. The
/// level is that repository's landed policy: `level` when it is the one at
/// `root`, and read from the session's own checkout when the working
/// directory has left it, so a policy elsewhere cannot lower the rule.
///
/// A path or a worktree registration that cannot be read refuses the edit
/// only where the rule refuses; at `warn` it is a warning, since such an
/// edit passed before the rule existed.
fn other_checkout_findings(
    request: &edit_guard::EditRequest,
    cwd: &std::path::Path,
    root: &std::path::Path,
    home: &std::path::Path,
    level: codeflow_core::hooks::policy::PolicyLevel,
) -> Result<Vec<codeflow_core::hooks::Violation>, edit_guard::EditError> {
    use codeflow_core::hooks::policy::PolicyLevel;
    let started = request
        .claude
        .then(codeflow_core::hooks::sandbox_state::session_start)
        .flatten();
    if started.is_none() && !level.is_active() {
        return Ok(Vec::new());
    }
    let session = other_checkout::Session {
        started: started.as_deref(),
        cwd,
        subagent: request.subagent,
    };
    let crossings = match other_checkout::crossings(request, &session, root, home) {
        Ok(crossings) => crossings,
        Err(error) => {
            let own = match other_checkout::session_policy_level(started.as_deref(), root, level) {
                Ok(Some(own)) => own,
                Ok(None) => level,
                Err(policy_error) => {
                    return Err(edit_guard::EditError(format!(
                        "{error}; cannot read the session checkout's policy: {policy_error}"
                    )));
                }
            };
            return match (level, own) {
                (PolicyLevel::Block, _) | (_, PolicyLevel::Block) => Err(error),
                _ if level.is_active() || own.is_active() => {
                    Ok(vec![other_checkout::unread(&error, PolicyLevel::Warn)])
                }
                _ => Ok(Vec::new()),
            };
        }
    };
    let mut findings = Vec::new();
    for crossing in crossings {
        let level = if crossing.own == root {
            level
        } else {
            codeflow_core::hooks::landed_policy::load(&crossing.own)
                .map_err(edit_guard::EditError)?
                .policy
                .git
                .other_checkout_writes
        };
        if level.is_active() {
            findings.push(crossing.violation(level));
        }
    }
    Ok(findings)
}

/// Resolve a `gh pr merge <arg>` target to its base branch via `gh pr view`
/// (empty `arg` = the current branch's PR). Bounded by
/// [`GUARD_PR_LOOKUP_SECS`](codeflow_core::hooks::guard_deadline::GUARD_PR_LOOKUP_SECS)
/// and best-effort: any failure returns `None`, which the guard treats as
/// doubt and blocks.
fn gh_pr_base(arg: &str) -> Option<String> {
    let arg = arg.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(gh_pr_base_blocking(&arg));
    });
    rx.recv_timeout(std::time::Duration::from_secs(
        codeflow_core::hooks::guard_deadline::GUARD_PR_LOOKUP_SECS,
    ))
    .unwrap_or(None)
}

fn gh_pr_base_blocking(arg: &str) -> Option<String> {
    let mut cmd = std::process::Command::new("gh");
    cmd.args(["pr", "view"]);
    if !arg.is_empty() {
        cmd.arg(arg);
    }
    cmd.args(["--json", "baseRefName", "-q", ".baseRefName"]);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    base_from_answer(out.stdout)
}

/// The base branch `gh` printed. OS text rule (issue 79): the base is judged
/// against protected globs, so a name that is not valid UTF-8 is not read as a
/// lossy lookalike, and only the answer's own newline is framing: a name that
/// ends in other whitespace keeps it. An unreadable answer remains unproven:
/// `git_guard::check_gh` refuses an unresolved base for a protected-merge check.
fn base_from_answer(stdout: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(stdout).ok()?;
    let base = text.strip_suffix('\n').unwrap_or(&text).to_string();
    (!base.is_empty()).then_some(base)
}

fn session_summary(stdin: &str) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
    match session_summary::record(
        &match super::project_root(&cwd) {
            Ok(root) => root,
            Err(error) => {
                eprintln!(
                    "codeflow: cannot read project root: {error}",
                    error = shown(&error)
                );
                return 2;
            }
        },
        stdin,
    ) {
        Ok(Some(path)) => {
            eprintln!(
                "codeflow session-summary: recorded to {}",
                codeflow_core::git::display_path(&path)
            );
            0
        }
        Ok(None) => {
            eprintln!("codeflow session-summary: not in a git repository, nothing to record");
            0
        }
        Err(e) => {
            let path = e.path.display().to_string();
            let finding = codeflow_core::remedy::Finding::new(
                format!(
                    "session ledger not written ({}); session unaffected",
                    e.cause
                ),
                codeflow_core::remedy::SESSION_SUMMARY_UNWRITTEN
                    .with(&[("repair", e.repair.words()), ("path", &path)]),
            );
            eprintln!("{}", finding.line("codeflow session-summary", "warning"));
            0
        }
    }
}

#[cfg(test)]
mod work_tests;

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::Duration;

    /// TSK-1082 review nit 3: the deadline's reason is written without the
    /// lock `std::io::stderr()` holds, so a main thread holding that lock
    /// cannot keep the refusal from being written.
    #[test]
    fn the_deadline_writes_its_reason_while_another_thread_holds_the_stderr_lock() {
        let held = std::io::stderr().lock();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let written = super::write_stderr_unlocked(
                b"codeflow guard-deadline test: written past a held stderr lock\n",
            );
            let _ = done.send(written.is_ok());
        });
        let result = finished.recv_timeout(std::time::Duration::from_secs(60));
        drop(held);
        assert_eq!(result, Ok(true));
    }

    /// Longer than any test run, so nothing but the end of the writer ends it.
    const HOUR: Duration = Duration::from_secs(3_600);

    /// TSK-1082 review nit 3: a write that never finishes, such as one to a
    /// stderr pipe nobody reads, holds the exit back by at most the wait. The
    /// receiving call is asked for that wait and for no other, read as a
    /// value, so no clock judges it.
    #[test]
    fn a_write_that_never_finishes_holds_the_exit_back_only_for_the_wait() {
        let declared = codeflow_core::hooks::limits::GUARD_REFUSAL_WRITE_WAIT.default;
        assert_eq!(super::REFUSAL_WRITE_WAIT, Duration::from_secs(declared));
        for wait in [super::REFUSAL_WRITE_WAIT, Duration::from_millis(10), HOUR] {
            let (_never, blocked) = std::sync::mpsc::channel::<()>();
            let mut asked = Vec::new();
            let finished = super::write_within(
                b"x".to_vec(),
                wait,
                move |_| {
                    let _ = blocked.recv();
                },
                |_, wait| {
                    asked.push(wait);
                    Err(RecvTimeoutError::Timeout)
                },
            );
            assert!(!finished, "a write that never finished counts as finished");
            assert_eq!(asked, [wait]);
        }
    }

    /// The end of the writer ends the wait: with the message as finished, and
    /// without one as unfinished. A wait that slept out its hour would run
    /// into the time limit of the test run.
    #[test]
    fn the_end_of_the_writer_ends_the_wait() {
        let written = super::write_within(b"x".to_vec(), HOUR, |_| {}, Receiver::recv_timeout);
        assert!(written);
        let stopped = super::write_within(
            b"x".to_vec(),
            HOUR,
            |_| std::panic::resume_unwind(Box::new("the writer stopped")),
            Receiver::recv_timeout,
        );
        assert!(!stopped);
    }

    /// An evaluation that allows the call while the refusal is being written
    /// comes too late. The writing is held until the evaluation has seen
    /// that, so the order is fixed without a clock.
    #[test]
    fn an_evaluation_that_ends_while_the_guard_refuses_does_not_allow_the_call() {
        let answer = super::FinalAnswer::default();
        let deadline = answer.clone();
        let (writing, started) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let refusing = std::thread::spawn(move || {
            deadline.refuse(|| {
                writing.send(()).unwrap();
                let _ = held.recv();
            });
        });
        started.recv().unwrap();
        let mut waited = false;
        let code = answer.evaluated(0, || {
            release.send(()).unwrap();
            refusing.join().unwrap();
            waited = true;
        });
        assert_eq!(code, 2, "the guard refused the call and then allowed it");
        assert!(waited, "the refusal was cut short");
    }

    /// The other order: the evaluation's own answer stands, and the deadline
    /// writes no refusal beside it.
    #[test]
    fn an_evaluation_that_ends_before_the_deadline_is_the_answer() {
        for code in [0, 2] {
            let answer = super::FinalAnswer::default();
            let evaluated = answer.evaluated(code, || panic!("no refusal to wait for"));
            assert_eq!(evaluated, code);
            answer.refuse(|| panic!("a refusal after the answer"));
        }
    }

    /// The real wait of a late evaluation ends with the refusing thread, also
    /// when that thread stopped before it could end the process.
    #[test]
    fn a_refusal_that_breaks_off_still_refuses() {
        let answer = super::FinalAnswer::default();
        let deadline = answer.clone();
        let (writing, started) = std::sync::mpsc::channel();
        let refusing = std::thread::spawn(move || {
            deadline.refuse(|| {
                writing.send(()).unwrap();
                std::panic::resume_unwind(Box::new("the refusing thread stopped"));
            });
        });
        started.recv().unwrap();
        let guard = super::GuardDeadline { answer, refusing };
        assert_eq!(guard.exit_code(0), 2);
    }

    #[test]
    fn r16_guard_payload_parse_errors_refuse() {
        assert_eq!(super::git_guard("{"), 2);
        assert_eq!(super::exec_guard_canary("{").code, Some(2));
    }
    #[test]
    fn r22_unreadable_payload_message_reports_refusal() {
        let error = codeflow_core::hooks::git_guard::PayloadError::Malformed("invalid JSON".into());
        let finding = super::payload_finding("git-guard", &error).line("codeflow", "error");
        assert!(finding.contains("refusing"), "{finding}");
        assert!(!finding.contains("allowing"), "{finding}");
    }

    #[test]
    fn r22_empty_payload_object_remains_valid() {
        assert!(codeflow_core::hooks::git_guard::HookPayload::parse("{}").is_ok());
    }

    use super::{base_from_answer, read_bounded_utf8};
    use std::io::Cursor;

    /// Round thirteen on issue 79: the base branch is exact, so a name that
    /// ends in a no-break space is not the protected name without it.
    #[test]
    fn the_base_branch_keeps_whitespace_that_is_part_of_its_name() {
        assert_eq!(
            base_from_answer(b"release\n".to_vec()).as_deref(),
            Some("release")
        );
        assert_eq!(
            base_from_answer("release\u{a0}\n".as_bytes().to_vec()).as_deref(),
            Some("release\u{a0}")
        );
        assert_eq!(base_from_answer(b"caf\xe9\n".to_vec()), None);
        assert_eq!(base_from_answer(b"\n".to_vec()), None);
    }

    #[test]
    fn schema_hook_input_is_bounded_and_requires_utf8() {
        assert_eq!(
            read_bounded_utf8(Cursor::new(b"hello"), 5).unwrap(),
            "hello"
        );
        assert!(read_bounded_utf8(Cursor::new(b"longer"), 5)
            .unwrap_err()
            .contains("input limit"));
        assert!(read_bounded_utf8(Cursor::new([0xff]), 5)
            .unwrap_err()
            .contains("UTF-8"));
    }
}
