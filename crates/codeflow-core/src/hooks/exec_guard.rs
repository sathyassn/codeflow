//! Shell execution policy, backed by the shared action table (ADR-0075).
//!
//! Catastrophic commands always block. Privilege, outward actions, secret
//! reads and headless peer runs use their existing policy levels. The family
//! classifier unwraps supported launchers; interpreter literals use the same
//! rule as the action they name. Enforcement-path references, in an
//! interpreter's code or in its arguments, use `git.hook_integrity`
//! (TSK-302). Writes to shell startup files refuse under
//! `security.shell_startup`, which no policy relaxes (TSK-242), and writes
//! to the default user and system git configuration files under
//! `git.hook_integrity`. Opaque
//! child programs remain outside this parser.

use crate::security::dangerous::DangerousModule;
use crate::security::headless::{headless_peer_run, HeadlessRun};
use crate::security::privilege::PrivilegeModule;
use crate::security::startup::saved_state::{Held, Hook};
use crate::security::{CheckContext, SecurityModule, SecurityPolicy, Verdict};

use super::policy::{PolicyLevel, SecuritySection};
use super::Violation;

thread_local! {
    /// Set while a Git runner body is judged: the runner reader already
    /// read every nested body, so a body's own runners are not read again.
    static RUNNER_BODY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Set while a command an option value carries is judged: the line's
    /// command reader already read every nested option value, so a body's
    /// own option values are not read again (TSK-1490).
    static OPTION_BODY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the judging of an option value's command until dropped.
struct OptionBody(bool);

impl OptionBody {
    fn enter() -> Self {
        Self(OPTION_BODY.replace(true))
    }
}

impl Drop for OptionBody {
    fn drop(&mut self) {
        OPTION_BODY.set(self.0);
    }
}

/// Marks the judging of a Git runner body until dropped.
struct RunnerBody(bool);

impl RunnerBody {
    fn enter() -> Self {
        Self(RUNNER_BODY.replace(true))
    }
}

impl Drop for RunnerBody {
    fn drop(&mut self) {
        RUNNER_BODY.set(self.0);
    }
}

/// Evaluate a Bash command against the `security` policy section.
///
/// Returns all violations found (at most one per module); the caller maps
/// block-level violations to exit 2 (deny) and warn-level to stderr advice.
/// Privilege checking is skipped when its level is `off`; catastrophic-command
/// checking is a non-relaxable floor.
#[must_use]
pub fn evaluate(command: &str, levels: &SecuritySection) -> Vec<Violation> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
    evaluate_at(command, levels, PolicyLevel::Block, &cwd, &cwd)
}

/// The catastrophic-command floor alone, which no policy relaxes: the first
/// check [`evaluate_at`] applies. It takes no policy, directory or
/// repository; doctor's Grok guard canary judges with it (TSK-215).
#[must_use]
pub fn evaluate_floor(command: &str) -> Vec<Violation> {
    evaluate_floor_at(command, None)
}

/// [`evaluate_floor`] with an explicit working directory for resolving
/// relative removal operands (TSK-1621 AC-18).
#[must_use]
pub fn evaluate_floor_at(command: &str, cwd: Option<&std::path::Path>) -> Vec<Violation> {
    let policy = SecurityPolicy::defaults();
    let ctx = CheckContext {
        command,
        sandbox_bypass: false,
        current_branch: "",
        policy: &policy,
    };
    DangerousModule
        .check_at(&ctx, cwd)
        .map(|verdict| dangerous_violation(&verdict))
        .into_iter()
        .collect()
}

/// Evaluate commands and interpreter literals at the shell's actual directory.
/// The shell is unknown, so no line is certified as prose.
#[must_use]
pub fn evaluate_at(
    command: &str,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
) -> Vec<Violation> {
    evaluate_in(command, false, levels, integrity, cwd, root)
}

/// Whether a call's command will run in a POSIX shell the prose grammar was
/// proved against (TSK-233). The `Bash` tool is a bash by name. A
/// `run_terminal_command` call runs in the user's own shell, so it counts only
/// on a Unix host whose `SHELL` names bash or zsh; on any other host, or when
/// the shell is unset or anything else, it is not shown to be POSIX and the
/// line keeps the raw 3.0.0 rules. Every other tool, `PowerShell` included, is
/// never POSIX here.
#[must_use]
pub fn shell_is_posix(tool_name: &str, shell: Option<&str>, unix_host: bool) -> bool {
    match tool_name {
        "Bash" => true,
        "run_terminal_command" => {
            unix_host
                && shell
                    .and_then(|path| path.rsplit('/').next())
                    .is_some_and(|name| matches!(name, "bash" | "zsh"))
        }
        _ => false,
    }
}

/// [`evaluate_at`] for a call whose shell is known. `posix` is true for the
/// Bash and `run_terminal_command` tools; only those lines can be certified
/// as prose (TSK-233), because the grammar is POSIX shell grammar and
/// Windows `PowerShell` reads `1,2`, `@name` and aliases differently.
#[must_use]
pub fn evaluate_in(
    command: &str,
    posix: bool,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
) -> Vec<Violation> {
    evaluate_ruled(
        command,
        posix,
        levels,
        integrity,
        cwd,
        root,
        &super::sandbox_state::Outcome::Relaxed,
    )
}

/// Add git-guard's refusals of an agent push of a line or the default
/// branch, read as git-guard reads them, whatever credential Git uses
/// (TSK-1479 AC-15). A finding already present is not repeated.
fn add_agent_push_refusals(command: &str, cwd: &std::path::Path, violations: &mut Vec<Violation>) {
    for finding in super::git_guard::agent_push_refusals(command, cwd) {
        if !violations
            .iter()
            .any(|existing| existing.rule == finding.rule && existing.message == finding.message)
        {
            violations.push(finding);
        }
    }
}

/// [`evaluate_ruled`] for the whole command of one hook call, the only place
/// a refusal can say that the command only writes text (TSK-1621). The
/// findings are the same; only their remedies can differ. A command carried
/// in an option, or run by Git, is judged by [`evaluate_ruled`] and never
/// gets these words: its finding joins the refusal of a call that does more
/// than that write.
#[must_use]
pub fn evaluate_call(
    command: &str,
    posix: bool,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
    outcome: &super::sandbox_state::Outcome,
) -> Vec<Violation> {
    let judge = |line: &str| evaluate_ruled(line, posix, levels, integrity, cwd, root, outcome);
    let mut violations = judge(command);
    // The reader's grammar is POSIX shell grammar, as for certified prose.
    if posix {
        crate::security::interpreter::name_text_file_write(
            command,
            cwd,
            root,
            &mut violations,
            judge,
        );
        super::copied_run::name_separate_calls(command, cwd, &mut violations);
    }
    violations
}

/// [`evaluate_in`] under the outcome [`super::sandbox_state`] selected for
/// the call (TSK-397): the line's rule, or the line's rule with the strict
/// branch added. Every check outside the interpreter-argument rule is the
/// same in both outcomes.
#[must_use]
pub fn evaluate_ruled(
    command: &str,
    posix: bool,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
    outcome: &super::sandbox_state::Outcome,
) -> Vec<Violation> {
    // A NUL byte ends a C string in the shell but not in the guard, so the
    // two would read different commands; refuse before any lexing (TSK-397
    // Codex review round 9).
    if command.contains('\0') {
        return vec![Violation::always_blocking(
            "git.hook_integrity",
            "the command holds a NUL byte, which the shell and the guard would read as different commands".to_string(),
            "remove the NUL byte from the command",
        )];
    }
    // Share one repository-facts snapshot across every check in this guard
    // invocation so worktree and protected-path resolution runs once.
    let _repo_facts = super::edit_guard::RepoFactsScope::enter();
    // The dangerous/privilege modules read only `command`; branch, sandbox
    // bypass, and the protected-path policy are irrelevant to them, so default
    // values suffice.
    let policy = SecurityPolicy::defaults();
    let ctx = CheckContext {
        command,
        sandbox_bypass: false,
        current_branch: "",
        policy: &policy,
    };

    // A consuming repository cannot turn the catastrophic floor off or
    // downgrade it to advice. The serialized key stays explicit for policy
    // compatibility, but a stale or hand-edited weaker value is not authority.
    //
    // A line that the strict prose tokenizer certifies (TSK-233) is judged by
    // none of the three raw-text checks below (the composed deletion check in
    // the dangerous module included): it runs only `echo`, `printf`, `grep`,
    // `cat` and `git grep` (TSK-1750) with their quoted words as data, and none
    // of them deletes. Its
    // redirect targets must be plain files on disk. Every other check still
    // runs on it, and every other line keeps the raw rules.
    let prose = posix
        && crate::security::prose::certify_with_writes(command).is_some_and(|certified| {
            crate::security::prose::writes_are_plain_files(&certified.writes, cwd)
        });
    let mut violations = if prose {
        Vec::new()
    } else {
        evaluate_floor_at(command, Some(cwd))
    };
    // A Git line naming a share, verbatim or device path refuses before any
    // check below can discover a repository or read its configuration
    // (TSK-1002 Codex review 10).
    if let Some(finding) = crate::security::git_preflight::namespace_violation(command) {
        violations.push(finding);
        return violations;
    }
    // Saved shell state: a pass of its own, appended last (TSK-1461).
    let saved_state = Held::enter(Hook::Exec);
    // `~` and `$HOME` name the home the line assigns before them (TSK-379).
    let line_home = super::git_guard::line_home::read(command);
    let _home = super::git_guard::line_home::Scope::enter(command, &line_home);
    // Shell startup files: always blocking, no policy key (TSK-242); the
    // default user and system git configuration files by the same check,
    // under `git.hook_integrity` at its level. A command the catastrophic
    // floor already refuses (`rm -rf /etc/*`) gets that one finding. A
    // certified prose line is judged here too: the startup check is a
    // write-target check, not a raw-text word check.
    if violations.is_empty() {
        Held::run(Hook::Exec, command, cwd);
        violations.extend(crate::security::startup::evaluate_with(
            command,
            cwd,
            &crate::security::startup::StartupEnv::from_process_at(cwd),
            integrity,
        ));
    }
    if violations.is_empty() {
        if let Some(finding) = super::git_guard::line_home::unread_violation(&line_home, integrity)
            .or_else(|| super::git_guard::line_home::named_enforcement(command, cwd, integrity))
        {
            violations.push(finding);
        }
    }
    // Programs the line's Git calls and program values run are judged as
    // commands of their own after the line's own findings, so a
    // hook-integrity refusal of the line itself still names that rule.
    let runs = runner_violations(
        command,
        posix,
        levels,
        integrity,
        cwd,
        root,
        outcome,
        &mut violations,
    );
    violations.extend(program_violations(
        command, posix, levels, integrity, cwd, root, outcome,
    ));
    violations.extend(runs);
    add_agent_push_refusals(command, cwd, &mut violations);
    if !prose && levels.privilege_escalation.is_active() {
        if let Some(verdict) = PrivilegeModule.check(&ctx) {
            violations.push(privilege_violation(levels.privilege_escalation, &verdict));
        }
    }
    if !prose {
        violations.extend(launch_violations(command, levels));
    }

    for violation in crate::security::outward::evaluate_at(command, levels, Some(cwd)) {
        let duplicate = violations.iter().any(|existing| {
            existing.rule == violation.rule
                && (existing.message == violation.message
                    || violation.rule == "security.privilege_escalation")
        });
        if !duplicate {
            violations.push(violation);
        }
    }
    // Commands carried in option values join after the line's own checks,
    // so a rule both meet is reported once, at its strongest.
    for finding in option_violations(command, posix, levels, integrity, cwd, root, outcome) {
        merge_strongest(&mut violations, finding);
    }
    merge_interpreter_violations(
        command,
        levels,
        integrity,
        cwd,
        root,
        outcome,
        &mut violations,
    );
    Held::finish(saved_state, &mut violations);
    violations
}

/// Evaluate interpreter arguments against both the process home and any
/// `HOME` the line assigns, merging the strongest finding per rule into
/// `violations`. Caller must keep the line-home `Scope` active so
/// `line_home::assigned()` sees the line's home.
fn merge_interpreter_violations(
    command: &str,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
    outcome: &super::sandbox_state::Outcome,
    violations: &mut Vec<Violation>,
) {
    // Interpreter code expands `~` with the home its process inherits: the
    // line's assigned home, judged besides the guard's own.
    let homes = std::iter::once(crate::portable_path::user_home())
        .chain(super::git_guard::line_home::assigned().map(Some));
    for home in homes {
        for finding in crate::security::interpreter::evaluate_ruled(
            command,
            levels,
            integrity,
            cwd,
            root,
            home.as_deref(),
            outcome.trigger(),
        ) {
            merge_strongest(violations, finding);
        }
    }
}

/// Keep one finding per rule, the strongest: a fixed level outranks a
/// configurable one, and a block outranks a warning, so a weaker finding
/// met first never hides an always-blocking one (TSK-302 review round 2).
/// A program Git runs from an environment variable, or a command-valued
/// `git config` write, judged as a command of its own in each directory it
/// may run in, or refused when its value or that directory cannot be
/// established (TSK-1002 Fable reviews 13 and 14, Codex reviews 12 and 13).
/// Each program takes the call's outcome, so a strict call judges it
/// strictly (TSK-397 Grok review 01).
fn program_violations(
    command: &str,
    posix: bool,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
    outcome: &super::sandbox_state::Outcome,
) -> Vec<Violation> {
    match crate::security::git_preflight::program_runs(command, cwd) {
        Ok(runs) => runs
            .iter()
            .flat_map(|(program, directory)| {
                evaluate_ruled(program, posix, levels, integrity, directory, root, outcome)
            })
            .collect(),
        Err(why) => vec![Violation::new(
            "security.secret_reads",
            levels.secret_reads,
            format!("cannot verify the program Git runs: {why}"),
            if crate::security::arguments::is_grep_command_line(command) {
                crate::remedy::GREP_SEARCH.remedy()
            } else {
                crate::remedy::SECRET_SELECTION.remedy()
            },
        )],
    }
}

/// Every command a program on the line runs from an option value, read by
/// the inventory both guards share (TSK-1490) through every nesting level
/// git-guard's command reader follows, judged as a command of its own in
/// each directory the line's commands may run in, so every check here,
/// the raw-text ones included, sees it as written bare. A value in a
/// command language the guard does not read refuses under hook integrity,
/// as git-guard refuses it. Each body takes the call's outcome.
fn option_violations(
    command: &str,
    posix: bool,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
    outcome: &super::sandbox_state::Outcome,
) -> Vec<Violation> {
    use crate::security::option_commands::{option_commands, unread_violation, Carried};
    if OPTION_BODY.get() {
        return Vec::new();
    }
    let segments = super::git_guard::expand_commands(command);
    let mut bodies: Vec<String> = Vec::new();
    let mut found = Vec::new();
    for segment in &segments {
        let mut words = super::git_guard::command_argv(segment);
        super::git_guard::strip_reserved_words(&mut words);
        let Some((program, args)) = super::git_guard::strip_launchers(&words) else {
            continue;
        };
        for carried in option_commands(program, args) {
            match carried {
                Carried::Command(body) => {
                    let body = super::git_guard::launched_script(&words, &body);
                    if !bodies.contains(&body) {
                        bodies.push(body);
                    }
                }
                refused => {
                    if integrity.is_active() {
                        found.extend(unread_violation(&refused, integrity));
                    }
                }
            }
        }
    }
    if bodies.is_empty() {
        return found;
    }
    let run = super::git_guard::run_dirs(&segments, cwd);
    let _body = OptionBody::enter();
    for body in &bodies {
        for directory in &run.dirs {
            found.extend(evaluate_ruled(
                body, posix, levels, integrity, directory, root, outcome,
            ));
        }
        // Where the line may move to a directory the guard cannot establish,
        // the body is judged after such a move too, so a relative name keeps
        // the unknown directory the bare command would have. The move has
        // no operand and adds no finding of its own, so every finding of
        // this pass is the body's and none is dropped.
        if run.unknown.is_some() {
            let moved = format!("{UNKNOWN_MOVE}; {body}");
            found.extend(evaluate_ruled(
                &moved, posix, levels, integrity, cwd, root, outcome,
            ));
        }
    }
    found
}

/// The directory change [`option_violations`] puts before a carried
/// command where the line's directory cannot be established: a return to
/// the previous directory, which the guard never reads, so the command
/// after it runs in an unknown directory. It has no operand, so no check
/// finds anything in it at any level; the tests hold both properties.
const UNKNOWN_MOVE: &str = "cd -";

/// Every command a Git call on the line runs itself, read with its
/// directory by git-guard's runner reader through every nesting level and
/// judged as a command of its own (operator decision 2026-10-29: Git
/// operand commands are judged as commands). A body is judged without
/// reading its runners again. The first hook-integrity write among the
/// bodies joins `line` when it has no finding yet. A runner the guard
/// cannot read refuses, under hook integrity when that rule is on and as
/// an unverified secret read otherwise.
/// Each body takes the call's outcome, so a strict call judges it strictly
/// (TSK-397 Grok review 01).
#[allow(clippy::too_many_arguments)]
fn runner_violations(
    command: &str,
    posix: bool,
    levels: &SecuritySection,
    integrity: PolicyLevel,
    cwd: &std::path::Path,
    root: &std::path::Path,
    outcome: &super::sandbox_state::Outcome,
    line: &mut Vec<Violation>,
) -> Vec<Violation> {
    if RUNNER_BODY.get() {
        return Vec::new();
    }
    match super::git_guard::git_runner_bodies(command, cwd) {
        Ok(bodies) => {
            if line.is_empty() {
                line.extend(super::git_guard::git_runner_write_violation_in(
                    &bodies, cwd, integrity,
                ));
            }
            // TSK-1479: on an admitted fetch or push, the GitHub CLI
            // credential helper's account finding is skipped; every other
            // finding on it stands.
            let admitted = super::agent_transport::admits(command, cwd, &bodies);
            let _body = RunnerBody::enter();
            // TSK-1680 (Grok AC-5 review): a fetch or pull the admission
            // does not admit runs no program, so a carried, configured or
            // helper program refuses even when it is harmless as a command.
            let fetch_program = (!admitted && levels.outward_actions.is_active())
                .then(|| {
                    bodies.iter().find(|body| {
                        body.verb
                            .as_deref()
                            .is_some_and(|verb| matches!(verb, "fetch" | "pull"))
                    })
                })
                .flatten()
                .map(|body| fetch_program_violation(levels.outward_actions, &body.command));
            bodies
                .iter()
                .flat_map(|body| {
                    let mut findings = evaluate_ruled(
                        &body.command,
                        posix,
                        levels,
                        integrity,
                        &body.directory,
                        root,
                        outcome,
                    );
                    if admitted && super::agent_transport::exempt_body(body) {
                        findings
                            .retain(|finding| !super::agent_transport::is_account_finding(finding));
                    }
                    findings
                })
                .chain(fetch_program)
                .chain(fetch_environment_violation(command, cwd, levels))
                .collect()
        }
        Err(why) if integrity.is_active() => {
            if !line
                .iter()
                .any(|finding| finding.rule == "git.hook_integrity")
            {
                line.push(super::git_guard::git_runner_unread(&why));
            }
            Vec::new()
        }
        Err(why) => vec![Violation::new(
            "security.secret_reads",
            levels.secret_reads,
            format!("cannot verify the program Git runs: {why}"),
            if crate::security::arguments::is_grep_command_line(command) {
                crate::remedy::GREP_SEARCH.remedy()
            } else {
                crate::remedy::SECRET_SELECTION.remedy()
            },
        )],
    }
}

/// The refusal of a program a fetch or pull would start (TSK-1680).
fn fetch_program_violation(level: PolicyLevel, program: &str) -> Violation {
    Violation::new(
        "security.outward_actions",
        level,
        format!(
            "fetch program: a fetch or pull would run `{program}`; outside the admitted GitHub CLI \
             credential helper, a fetch or pull runs no program, so remove the option, setting or \
             variable that names it"
        ),
        crate::remedy::OUTWARD_ACTION.remedy(),
    )
}

/// TSK-1680 (Grok AC-5 review): a program value the line assigns
/// (`GIT_SSH_COMMAND`, `GIT_SSH`, `GIT_ASKPASS` and the rest the preflight
/// reads) reaches a fetch or pull on the line, which runs no program, so it
/// refuses. An assignment the preflight cannot read is refused there.
fn fetch_environment_violation(
    command: &str,
    cwd: &std::path::Path,
    levels: &SecuritySection,
) -> Option<Violation> {
    if !levels.outward_actions.is_active() {
        return None;
    }
    let values = crate::security::git_preflight::program_values(command).ok()?;
    let first = values.first()?;
    runs_fetch(command, cwd).then(|| fetch_program_violation(levels.outward_actions, first))
}

/// Whether the line runs `git fetch` or `git pull`, its Git calls read and
/// their aliases expanded as the program preflight reads them. A call whose
/// alias cannot be expanded counts.
fn runs_fetch(command: &str, cwd: &std::path::Path) -> bool {
    let homes = std::iter::once(crate::portable_path::user_home())
        .chain(super::git_guard::line_home::assigned().map(Some));
    for home in homes {
        for call in crate::security::outward::unwrapped_commands(command, cwd, home.as_deref()) {
            let Some((program, rest)) = call.args.split_first() else {
                continue;
            };
            if super::git_guard::git_arguments(program, rest).is_none() {
                continue;
            }
            let Ok(call) = crate::security::interpreter::git_alias_expanded(call, command) else {
                return true;
            };
            let Some((program, rest)) = call.args.split_first() else {
                continue;
            };
            if super::git_guard::git_arguments(program, rest).is_some_and(|args| {
                super::git_guard::git_subcommand(&args)
                    .is_some_and(|(verb, _)| matches!(verb, "fetch" | "pull"))
            }) {
                return true;
            }
        }
    }
    false
}

fn merge_strongest(violations: &mut Vec<Violation>, finding: Violation) {
    let strength = |v: &Violation| (v.level_fixed, v.level == PolicyLevel::Block);
    match violations.iter_mut().find(|v| v.rule == finding.rule) {
        Some(existing) if strength(&finding) > strength(existing) => *existing = finding,
        Some(_) => {}
        None => violations.push(finding),
    }
}

pub(crate) fn headless_violation(level: PolicyLevel, run: &HeadlessRun) -> Violation {
    let enforcement = if level == PolicyLevel::Block {
        "configured policy refuses it"
    } else {
        "the configured warn level lets a script outside a delegation run"
    };
    Violation::new(
        "security.headless_peer_runs",
        level,
        format!(
            "headless peer run `{}`{}: peer seats run interactively, so a headless run has no \
             verified native session, task tools or recheckable thread",
            run.form,
            if run.parsed {
                ""
            } else {
                " (the line could not be fully parsed; its text names the peer with a \
                 headless flag, which inline text such as a heredoc or quoted message \
                 may not do)"
            }
        ) + &crate::hooks::git_guard::unread_program_hint(&run.unread),
        crate::remedy::HEADLESS_PEER_RUN.with(&[("enforcement", enforcement)]),
    )
}

/// The findings of the rules on what a line launches: a headless peer run
/// and a command that ends programs by name or pattern (TSK-1830).
fn launch_violations(command: &str, levels: &SecuritySection) -> Vec<Violation> {
    let mut found = Vec::new();
    if levels.headless_peer_runs.is_active() {
        if let Some(run) = headless_peer_run(command) {
            found.push(headless_violation(levels.headless_peer_runs, &run));
        }
    }
    if levels.process_kill.is_active() {
        if let Some(kill) = crate::security::process_kill::process_kill(command) {
            found.push(process_kill_violation(levels.process_kill, &kill));
        }
    }
    found
}

/// The one refusal of a command that ends programs by name or pattern
/// (TSK-1830 AC-3): the rule, the setting and the way.
pub(crate) fn process_kill_violation(
    level: PolicyLevel,
    kill: &crate::security::process_kill::ProcessKill,
) -> Violation {
    let enforcement = if level == PolicyLevel::Block {
        "the configured policy refuses it"
    } else {
        "the configured warn level lets it run"
    };
    Violation::new(
        "security.process_kill",
        level,
        format!(
            "`{}` can end the programs of every other session of the same account: end \
             only a process that you started, by its number",
            kill.program
        ),
        crate::remedy::PROCESS_KILL.with(&[("enforcement", enforcement)]),
    )
}

fn dangerous_violation(verdict: &Verdict) -> Violation {
    Violation::always_blocking(
        "security.dangerous_commands",
        format!(
            "{cat}: {reason} (pattern `{pat}`)",
            cat = verdict.category,
            reason = verdict.reason,
            pat = verdict.pattern,
        ),
        "destructive commands have no sanctioned path — do not run them; if this is a false positive, scope the command away from system paths",
    )
}

fn privilege_violation(level: PolicyLevel, verdict: &Verdict) -> Violation {
    let enforcement = if level == PolicyLevel::Block {
        "policy refuses it; the operator runs privileged commands"
    } else {
        "the configured warn level advises only"
    };
    Violation::new(
        "security.privilege_escalation",
        level,
        format!(
            "{cat}: {reason} (pattern `{pat}`)",
            cat = verdict.category,
            reason = verdict.reason,
            pat = verdict.pattern,
        ),
        crate::remedy::PRIVILEGE_ESCALATION.with(&[("enforcement", enforcement)]),
    )
}

#[cfg(all(test, unix))]
#[path = "agent_transport_tests.rs"]
mod agent_transport_tests;

#[cfg(all(test, unix))]
#[path = "false_matches_tests.rs"]
mod false_matches_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn test_shell_is_posix_by_tool_and_shell() {
        use super::shell_is_posix;
        assert!(shell_is_posix("Bash", None, true));
        assert!(shell_is_posix("Bash", Some("/usr/bin/fish"), false));
        for shell in ["/bin/zsh", "/opt/homebrew/bin/bash", "zsh"] {
            assert!(shell_is_posix("run_terminal_command", Some(shell), true));
            assert!(!shell_is_posix("run_terminal_command", Some(shell), false));
        }
        for shell in [
            None,
            Some(""),
            Some("/usr/bin/fish"),
            Some("/bin/dash"),
            Some("pwsh"),
            Some("C:\\x\\cmd.exe"),
        ] {
            assert!(
                !shell_is_posix("run_terminal_command", shell, true),
                "{shell:?}"
            );
        }
        for tool in ["PowerShell", "Read", "", "bash"] {
            assert!(!shell_is_posix(tool, Some("/bin/bash"), true), "{tool}");
        }
    }

    use super::*;
    use crate::hooks::any_blocking;

    fn levels(dangerous: PolicyLevel, privilege: PolicyLevel) -> SecuritySection {
        SecuritySection {
            dangerous_commands: dangerous,
            privilege_escalation: privilege,
            headless_peer_runs: PolicyLevel::Warn,
            ..SecuritySection::default()
        }
    }

    #[test]
    fn test_headless_peer_run_blocks_by_default_and_warns_when_set() {
        let v = evaluate("codex exec 'fix it'", &SecuritySection::default());
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "security.headless_peer_runs");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(any_blocking(&v));
        assert!(v[0].message.contains("`codex exec`"));
        assert!(v[0].remedy.contains("codeflow delegate"));

        let warn = SecuritySection {
            headless_peer_runs: PolicyLevel::Warn,
            ..SecuritySection::default()
        };
        let v = evaluate("claude -p 'review'", &warn);
        assert_eq!(v[0].level, PolicyLevel::Warn);
        assert!(!any_blocking(&v));
        let block = SecuritySection::default();

        let off = SecuritySection {
            headless_peer_runs: PolicyLevel::Off,
            ..SecuritySection::default()
        };
        assert!(evaluate("grok -p x", &off).is_empty());
        assert!(evaluate("codex --version", &block).is_empty());
    }

    /// The `security.process_kill` findings of `command` in a scratch
    /// directory at `level`.
    fn process_kill_findings(command: &str, level: PolicyLevel) -> Vec<Violation> {
        let dir = tempfile::tempdir().unwrap();
        let section = SecuritySection {
            process_kill: level,
            ..SecuritySection::default()
        };
        evaluate_at(
            command,
            &section,
            PolicyLevel::Block,
            dir.path(),
            dir.path(),
        )
        .into_iter()
        .filter(|v| v.rule == "security.process_kill")
        .collect()
    }

    /// TSK-1830 AC-1: at the default `block` each name or pattern form is
    /// refused, at `warn` it is reported and runs, at `off` nothing is
    /// reported. The default policy is `block`.
    #[test]
    fn a_kill_by_name_or_pattern_follows_the_process_kill_level() {
        assert_eq!(SecuritySection::default().process_kill, PolicyLevel::Block);
        for form in crate::security::process_kill::REFUSED_FORMS {
            let block = process_kill_findings(form, PolicyLevel::Block);
            assert_eq!(block.len(), 1, "block: {form}: {block:?}");
            assert!(any_blocking(&block), "block: {form}");
            let warn = process_kill_findings(form, PolicyLevel::Warn);
            assert_eq!(warn.len(), 1, "warn: {form}: {warn:?}");
            assert_eq!(warn[0].level, PolicyLevel::Warn, "warn: {form}");
            assert!(!any_blocking(&warn), "warn: {form}");
            assert!(
                process_kill_findings(form, PolicyLevel::Off).is_empty(),
                "off: {form}"
            );
        }
    }

    /// TSK-1830 review point 1: the refusal repeats no word of the command,
    /// only the fixed program name.
    #[test]
    fn the_process_kill_refusal_repeats_no_word_of_the_command() {
        for (line, program) in [
            ("pkill -f 'evil-marker-text'", "pkill"),
            ("killall evil-marker-text", "killall"),
            ("kill $(pgrep -f evil-marker-text)", "kill"),
        ] {
            let found = process_kill_findings(line, PolicyLevel::Block);
            assert_eq!(found.len(), 1, "{line}: {found:?}");
            let shown = found[0].render("exec-guard");
            assert!(!shown.contains("evil-marker-text"), "{line}: {shown}");
            assert!(shown.contains(&format!("`{program}` can end")), "{shown}");
        }
    }

    /// TSK-1830 review point 3: an inline program is refused where the kill
    /// stands in a call that starts a program; text that only holds the
    /// word is no call.
    #[test]
    fn an_inline_program_is_refused_only_for_a_call_that_kills() {
        for line in [
            "python3 -c \"import os; os.system('pkill -f cargo')\"",
            "python3 -c \"import subprocess; subprocess.run(['killall', 'node'])\"",
            "node -e \"require('child_process').execSync('pkill -f cargo')\"",
        ] {
            let found = process_kill_findings(line, PolicyLevel::Block);
            assert_eq!(found.len(), 1, "{line}: {found:?}");
        }
        for line in [
            "python3 -c \"print('pkill is refused')\"",
            "node -e \"console.log('killall and xargs kill')\"",
        ] {
            let found = process_kill_findings(line, PolicyLevel::Block);
            assert!(found.is_empty(), "{line}: {found:?}");
        }
    }

    /// TSK-1830 third and fourth reads: the language comes from the
    /// interpreter the line starts. Under `node` the program is judged by
    /// its words: a start word and a kill by name refuse wherever they
    /// stand, a comment included, while a comment alone and an ordinary
    /// program that starts `git` pass. Under `python3` or `perl` a `//`
    /// after code is code, also when the program holds JavaScript words.
    /// The refusal says how to write such a program instead.
    #[test]
    fn the_language_comes_from_the_interpreter_the_line_starts() {
        for line in [
            "node -e \"// never pkill -f cargo here\nconsole.log('ok')\"",
            "node -e \"require('child_process').execSync('git status')\"",
            // Signal 0 to the own group only asks whether it exists.
            "node -e \"require('child_process').spawnSync('kill', ['-0', '0'])\"",
            "deno eval \"require('node:child_process').spawnSync('kill', ['-0', '0'])\"",
        ] {
            let found = process_kill_findings(line, PolicyLevel::Block);
            assert!(found.is_empty(), "{line}: {found:?}");
        }
        for line in [
            "python3 -c \"s = 'const let require('; n = 7 // 2; import os; os.system('pkill -f cargo')\"",
            "perl -e 'my $s = \"let\"; my $x = $a // 1; system(\"pkill -f cargo\");'",
            "node -e \"const r = /a\\/\\//; require('child_process').execSync('pkill -f cargo')\"",
            "node -e \"const q = /'/; require('child_process').execSync('pkill -f cargo')\"",
            "node -e \"require('child_process').execSync('ls'); // execSync('pkill -f cargo')\"",
            // The target 0, the caller's whole group, in a literal list.
            "node -e \"require('child_process').spawnSync('kill', ['-9', '0'])\"",
            "deno eval \"require('node:child_process').spawnSync('kill', ['-TERM', '0'])\"",
        ] {
            let found = process_kill_findings(line, PolicyLevel::Block);
            assert_eq!(found.len(), 1, "{line}: {found:?}");
            assert!(
                found[0].remedy.contains("write it in a file"),
                "{}",
                found[0].remedy
            );
        }
    }

    /// TSK-1830 AC-2: `kill` with literal numbers and `pkill -P <pid>` are
    /// allowed at every level.
    #[test]
    fn a_kill_by_literal_number_is_allowed_at_every_level() {
        for level in [
            PolicyLevel::Block,
            PolicyLevel::Warn,
            PolicyLevel::Allow,
            PolicyLevel::Off,
        ] {
            for form in crate::security::process_kill::ALLOWED_FORMS {
                let found = process_kill_findings(form, level);
                assert!(found.is_empty(), "{level:?}: {form}: {found:?}");
            }
        }
    }

    /// TSK-1830 second read, point 3: a kill that `xargs` starts through a
    /// shell body or a second wrapper keeps the mark that its input feeds
    /// it, so a literal number written after it does not make it allowed.
    #[test]
    fn a_kill_under_xargs_keeps_its_mark_through_a_shell_body_and_a_wrapper() {
        for form in [
            "pgrep name | xargs sh -c 'kill 123'",
            "pgrep name | xargs bash -c 'nohup kill -TERM 123'",
            "pgrep name | xargs setsid kill 123",
            "pgrep name | xargs flock /tmp/build.lock kill 123",
        ] {
            let found = process_kill_findings(form, PolicyLevel::Block);
            assert_eq!(found.len(), 1, "{form}: {found:?}");
            assert_eq!(found[0].level, PolicyLevel::Block, "{form}");
        }
        for form in ["kill 123", "setsid kill 123", "sh -c 'kill 123'"] {
            let found = process_kill_findings(form, PolicyLevel::Block);
            assert!(found.is_empty(), "{form}: {found:?}");
        }
    }

    /// TSK-1830 AC-3: the refusal is one message naming the rule, the
    /// setting and the way: end only a process that you started, by its
    /// number.
    #[test]
    fn the_process_kill_refusal_names_the_rule_the_setting_and_the_way() {
        let found = process_kill_findings("pkill -f cargo", PolicyLevel::Block);
        assert_eq!(found.len(), 1, "{found:?}");
        let v = &found[0];
        assert_eq!(v.rule, "security.process_kill");
        assert!(
            v.message
                == "`pkill` can end the programs of every other session of the same account: \
                    end only a process that you started, by its number",
            "{}",
            v.message
        );
        assert!(
            v.remedy
                .contains("end only a process that you started, by its number"),
            "{}",
            v.remedy
        );
        assert!(v.remedy.contains("security.process_kill"), "{}", v.remedy);
        assert!(v.remedy.contains("pkill -P <pid>"), "{}", v.remedy);
        let shown = v.render("exec-guard");
        assert!(
            shown.starts_with(
                "codeflow exec-guard: BLOCKED — policy rule security.process_kill (block)"
            ),
            "{shown}"
        );
        assert_eq!(shown.matches("BLOCKED").count(), 1, "{shown}");
    }

    /// A help or version invocation raises nothing at `warn` or `block`; the
    /// same tokens given as data still raise the headless rule (TSK-141 AC-3).
    #[test]
    fn a_help_invocation_passes_and_its_data_twin_is_reported_at_every_level() {
        for level in [PolicyLevel::Warn, PolicyLevel::Block] {
            let section = SecuritySection {
                headless_peer_runs: level,
                ..SecuritySection::default()
            };
            for (help, twin) in crate::security::guard_forms::HELP_PAIRS {
                assert!(evaluate(help, &section).is_empty(), "{level:?}: {help}");
                let v = evaluate(twin, &section);
                assert_eq!(v.len(), 1, "{level:?}: {twin}");
                assert_eq!(v[0].rule, "security.headless_peer_runs", "{twin}");
                assert_eq!(v[0].level, level, "{twin}");
                assert_eq!(any_blocking(&v), level == PolicyLevel::Block, "{twin}");
            }
        }
    }

    /// A peer run through a package runner is reported as its direct form
    /// at `warn` and `block`, and its help passes (TSK-141 AC-6).
    #[test]
    fn a_package_runner_peer_run_is_reported_as_its_direct_form_at_every_level() {
        for level in [PolicyLevel::Warn, PolicyLevel::Block] {
            let section = SecuritySection {
                headless_peer_runs: level,
                ..SecuritySection::default()
            };
            for (direct, runner) in crate::security::guard_forms::PACKAGE_RUNNER_PAIRS {
                let expected = evaluate(direct, &section);
                let v = evaluate(runner, &section);
                assert_eq!(v.len(), expected.len(), "{level:?}: {runner}");
                for (got, want) in v.iter().zip(&expected) {
                    assert_eq!(got.rule, want.rule, "{runner}");
                    assert_eq!(got.level, level, "{runner}");
                }
                assert_eq!(any_blocking(&v), any_blocking(&expected), "{runner}");
            }
        }
    }

    /// Each composed deletion is refused under `security.dangerous_commands`
    /// with its equivalent's message when the target is proven, alone and
    /// nested; a project deletion raises nothing (TSK-141 AC-1, AC-2).
    #[test]
    fn a_composed_deletion_is_refused_as_its_rm_equivalent() {
        use crate::security::guard_forms::{COMPOSED_PAIRS, NESTINGS, PROJECT_DELETIONS};
        let section = SecuritySection::default();
        for (form, equivalent) in COMPOSED_PAIRS {
            let expected = evaluate(equivalent, &section);
            assert_eq!(expected.len(), 1, "{equivalent}");
            assert_eq!(expected[0].rule, "security.dangerous_commands");
            for nesting in NESTINGS {
                let nested = nesting.replace("{}", form);
                let v = evaluate(&nested, &section);
                let refused: Vec<_> = v
                    .iter()
                    .filter(|v| v.rule == "security.dangerous_commands")
                    .collect();
                assert_eq!(refused.len(), 1, "{nested}");
                assert!(any_blocking(&v), "{nested}");
                if *nesting == "{}" {
                    if matches!(
                        *form,
                        "ls ~ | xargs -n 1 rm -rf" | "ls /etc | xargs -I{} rm -rf /etc/{}"
                    ) {
                        // These modes now refuse as unproven, preserving the
                        // blocking verdict without claiming an exact target.
                        assert!(
                            refused[0].message.contains("target cannot be proven"),
                            "{form}"
                        );
                        continue;
                    }
                    // A target reached on only some paths says so; the
                    // pattern it names is the equivalent's either way.
                    let pattern = |m: &str| m.rfind("(pattern").map(|at| m[at..].to_string());
                    if refused[0].message.contains("one of several values") {
                        assert_eq!(
                            pattern(&refused[0].message),
                            pattern(&expected[0].message),
                            "{form} as {equivalent}"
                        );
                    } else {
                        assert_eq!(
                            refused[0].message, expected[0].message,
                            "{form} as {equivalent}"
                        );
                    }
                }
            }
        }
        for command in PROJECT_DELETIONS {
            for nesting in NESTINGS {
                let nested = nesting.replace("{}", command);
                assert!(evaluate(&nested, &section).is_empty(), "{nested}");
            }
        }
    }

    /// TSK-1490 AC-1: a command a program runs from one of its option
    /// values gets every rule the command gets written bare. Each row names
    /// the rule. A row may add a rule of its own: the carried words stay on
    /// the line, and a closed rule refuses a line it cannot resolve beside
    /// them.
    #[test]
    fn a_command_in_an_option_value_gets_the_bare_verdict() {
        use crate::security::guard_forms::{
            OPTION_BARE_EXEC, OPTION_CARRIERS, OPTION_CLONE_CARRIERS, OPTION_CLONE_EXEC,
        };
        // An owned, empty directory: a recursive reader walks nothing of
        // this checkout.
        let section = SecuritySection::default();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rules = |cmd: &str| -> std::collections::BTreeSet<String> {
            evaluate_at(cmd, &section, PolicyLevel::Block, root, root)
                .into_iter()
                .map(|v| v.rule)
                .collect()
        };
        let mut failed = Vec::new();
        for (forms, values, bare_of) in [
            (OPTION_CARRIERS, OPTION_BARE_EXEC, "{}"),
            (OPTION_CLONE_CARRIERS, OPTION_CLONE_EXEC, "git clone {} o/r"),
        ] {
            for value in values {
                let bare = rules(&bare_of.replace("{}", value));
                assert!(!bare.is_empty(), "{value}");
                for form in forms {
                    let carried = form.replace("{}", value);
                    let got = rules(&carried);
                    if !bare.is_subset(&got) {
                        failed.push(format!("{carried}: {got:?}, want {bare:?}"));
                    }
                }
            }
        }
        for (carried, bare_line) in crate::security::guard_forms::OPTION_ASSIGNMENTS {
            let bare = rules(bare_line);
            assert!(!bare.is_empty(), "{bare_line}");
            let got = rules(carried);
            if !bare.is_subset(&got) {
                failed.push(format!("{carried}: {got:?}, want {bare:?}"));
            }
        }
        assert!(
            failed.is_empty(),
            "{} rows:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// TSK-1490 AC-1: a carried command gets the bare
    /// command's rule at the level the policy sets it to, block, warn or
    /// off, and nothing of that rule when the bare command gets nothing.
    #[test]
    fn a_command_in_an_option_value_takes_the_bare_rule_at_each_level() {
        use crate::security::guard_forms::{OPTION_ASSIGNMENTS, OPTION_CARRIERS};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Each bare command with the one rule it meets; the carried form
        // may meet other rules of its own (see the test above).
        let mut triples: Vec<(String, String, &str)> = Vec::new();
        for (value, rule) in [
            ("cat ~/.ssh/id_rsa", "security.secret_reads"),
            ("claude -p hi", "security.headless_peer_runs"),
            ("sudo id", "security.privilege_escalation"),
        ] {
            for form in OPTION_CARRIERS {
                triples.push((form.replace("{}", value), value.to_string(), rule));
            }
        }
        for (carried, bare) in OPTION_ASSIGNMENTS {
            triples.push((
                (*carried).to_string(),
                (*bare).to_string(),
                "security.privilege_escalation",
            ));
        }
        let mut failed = Vec::new();
        for level in [PolicyLevel::Block, PolicyLevel::Warn, PolicyLevel::Off] {
            // Outward actions are off, so a download tool's own outward
            // finding stands apart from the rule compared.
            let section = SecuritySection {
                secret_reads: level,
                headless_peer_runs: level,
                privilege_escalation: level,
                outward_actions: PolicyLevel::Off,
                ..SecuritySection::default()
            };
            let level_of = |cmd: &str, rule: &str| -> Option<(PolicyLevel, bool)> {
                evaluate_at(cmd, &section, PolicyLevel::Block, root, root)
                    .into_iter()
                    .find(|v| v.rule == rule)
                    .map(|v| (v.level, v.level_fixed))
            };
            for (carried, bare, rule) in &triples {
                let (want, got) = (level_of(bare, rule), level_of(carried, rule));
                if want != got {
                    failed.push(format!(
                        "{level:?} {rule} {carried}: {got:?}, want {want:?}"
                    ));
                }
            }
        }
        assert!(
            failed.is_empty(),
            "{} rows:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// TSK-1490 AC-1: a carried relative read after a
    /// directory change the guard cannot establish refuses as a possible
    /// secret read, as the read written bare does, with the text rule
    /// relaxed so that rule alone answers.
    #[test]
    fn a_carried_read_keeps_an_unknown_directory() {
        use crate::hooks::policy::TextGuard;
        use crate::security::guard_forms::OPTION_UNKNOWN_DIRECTORY;
        let section = SecuritySection {
            text_guard: TextGuard::Relaxed,
            secret_reads: PolicyLevel::Block,
            ..SecuritySection::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let secret = |cmd: &str| {
            evaluate_at(cmd, &section, PolicyLevel::Block, root, root)
                .iter()
                .any(|v| v.rule == "security.secret_reads")
        };
        for (carried, bare) in OPTION_UNKNOWN_DIRECTORY {
            assert!(secret(bare), "{bare}");
            assert!(secret(carried), "{carried}");
        }
    }

    /// TSK-1490 AC-7: a carried command the program runs in another literal
    /// directory is judged there, as the command written bare after a
    /// change to that directory is; one run in a directory the guard cannot
    /// establish refuses under hook integrity.
    #[test]
    fn a_carried_command_is_judged_where_it_runs() {
        use crate::security::guard_forms::OPTION_UNKNOWN_RUN_DIRECTORIES;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let section = SecuritySection::default();
        let found = |cmd: &str| evaluate_at(cmd, &section, PolicyLevel::Block, root, root);
        let mut failed = Vec::new();
        if let Some(home) = crate::portable_path::user_home() {
            let ssh = crate::portable_path::slashed(&home.join(".ssh"));
            let bare = format!("cd {ssh} && cat config");
            assert!(
                found(&bare)
                    .iter()
                    .any(|v| v.rule == "security.secret_reads"),
                "{bare}"
            );
            for carried in [
                format!("fd -C {ssh} -x cat config"),
                format!("fd x -x cat config -- ';' -C {ssh}"),
                format!("tar -C {ssh} -cf /tmp/a.tar -I 'cat config' ."),
            ] {
                if !found(&carried)
                    .iter()
                    .any(|v| v.rule == "security.secret_reads")
                {
                    failed.push(format!("judge where it runs: {carried}"));
                }
            }
        }
        // Findings merge one per rule, and the command is also judged as run
        // in an unknown directory, whose Git runner reader may refuse first;
        // git-guard's own test checks the directory reason.
        for form in OPTION_UNKNOWN_RUN_DIRECTORIES {
            let cmd = form.replace("{}", "git commit -m x");
            let got = found(&cmd);
            if !got
                .iter()
                .any(|v| v.rule == "git.hook_integrity" && v.level == PolicyLevel::Block)
            {
                failed.push(format!("refuse: {cmd}: {got:?}"));
            }
        }
        assert!(
            failed.is_empty(),
            "{} rows:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// TSK-1490: a startup setting whose value sets the
    /// startup-command setting again refuses under hook integrity with its
    /// own reason at every privilege level, with outward actions off.
    #[test]
    fn a_startup_setting_nested_in_an_option_value_refuses() {
        use crate::security::guard_forms::OPTION_NESTED_SETTINGS;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut failed = Vec::new();
        for level in [PolicyLevel::Block, PolicyLevel::Warn, PolicyLevel::Off] {
            let section = SecuritySection {
                privilege_escalation: level,
                outward_actions: PolicyLevel::Off,
                ..SecuritySection::default()
            };
            for cmd in OPTION_NESTED_SETTINGS {
                let got = evaluate_at(cmd, &section, PolicyLevel::Block, root, root);
                if !got.iter().any(|v| {
                    v.rule == "git.hook_integrity"
                        && v.level == PolicyLevel::Block
                        && v.message.contains("startup setting")
                }) {
                    failed.push(format!("{level:?} {cmd}: {got:?}"));
                }
            }
        }
        assert!(
            failed.is_empty(),
            "{} rows:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// TSK-1490 AC-8 control: git-guard now reads Git through the
    /// privilege launchers, and exec-guard's privilege rule still refuses
    /// each of them at its default level; turning the rule off removes
    /// only its own finding.
    #[test]
    fn a_privilege_launcher_before_git_keeps_the_privilege_rule() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for cmd in [
            "sudo git -C /scratch commit -m x",
            "doas git -C /scratch commit -m x",
            "pkexec git -C /scratch commit -m x",
        ] {
            let default = evaluate_at(
                cmd,
                &SecuritySection::default(),
                PolicyLevel::Block,
                root,
                root,
            );
            assert!(
                default
                    .iter()
                    .any(|v| v.rule == "security.privilege_escalation"
                        && v.level == PolicyLevel::Block),
                "{cmd}: {default:?}"
            );
            let off = SecuritySection {
                privilege_escalation: PolicyLevel::Off,
                ..SecuritySection::default()
            };
            let got = evaluate_at(cmd, &off, PolicyLevel::Block, root, root);
            assert!(
                !got.iter()
                    .any(|v| v.rule == "security.privilege_escalation"),
                "{cmd}: {got:?}"
            );
        }
    }

    /// TSK-1490: the move a carried command is judged after, where the
    /// line's directory is unknown, leaves the directory unknown and finds
    /// nothing itself at any level, the strict text rule included, so the
    /// carried command's findings are its own and none is dropped.
    #[test]
    fn the_unknown_directory_move_adds_no_finding_of_its_own() {
        use crate::hooks::policy::TextGuard;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let blocking = SecuritySection {
            text_guard: TextGuard::Strict,
            secret_reads: PolicyLevel::Block,
            headless_peer_runs: PolicyLevel::Block,
            privilege_escalation: PolicyLevel::Block,
            ..SecuritySection::default()
        };
        let alone = evaluate_at(
            &format!("{UNKNOWN_MOVE}; true"),
            &blocking,
            PolicyLevel::Block,
            root,
            root,
        );
        assert!(alone.is_empty(), "{alone:?}");
        let relaxed = SecuritySection {
            text_guard: TextGuard::Relaxed,
            ..blocking.clone()
        };
        let moved = evaluate_at(
            &format!("{UNKNOWN_MOVE}; cat auth.json"),
            &relaxed,
            PolicyLevel::Block,
            root,
            root,
        );
        assert!(
            moved.iter().any(|v| v.rule == "security.secret_reads"),
            "{moved:?}"
        );
        let rules = |cmd: &str| -> std::collections::BTreeSet<String> {
            evaluate_at(cmd, &blocking, PolicyLevel::Block, root, root)
                .into_iter()
                .map(|v| v.rule)
                .collect()
        };
        let carried = "cd \"$D\"; man -P 'cat notes.txt' ls";
        let bare = "cd \"$D\"; man ls";
        assert_eq!(rules(carried), rules(bare), "{carried}");
    }

    /// TSK-1490: an option value in a command language
    /// the guard does not read refuses under hook integrity; an ordinary
    /// value, another option or a form the reader does not reach adds no
    /// rule to the command without it (AC-2).
    #[test]
    fn an_option_value_the_guard_cannot_read_refuses_and_ordinary_values_keep_their_verdict() {
        use crate::security::guard_forms::{OPTION_CONTROLS, OPTION_LANGUAGES};
        let section = SecuritySection::default();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rules = |cmd: &str| -> std::collections::BTreeSet<String> {
            evaluate_at(cmd, &section, PolicyLevel::Block, root, root)
                .into_iter()
                .map(|v| v.rule)
                .collect()
        };
        let mut failed = Vec::new();
        for cmd in OPTION_LANGUAGES {
            let got = rules(cmd);
            if !got.contains("git.hook_integrity") {
                failed.push(format!("refuse {cmd}: {got:?}"));
            }
        }
        for (cmd, without) in OPTION_CONTROLS {
            let (got, want) = (rules(cmd), rules(without));
            if got != want {
                failed.push(format!("keep {cmd}: {got:?}, want {want:?}"));
            }
        }
        assert!(
            failed.is_empty(),
            "{} rows:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// TSK-397 design D: where the strict rule applies, a run-time word
    /// given to `rm` or `find` refuses under the directory check, never as a
    /// dangerous deletion; the baseline allows these, as the line did.
    #[test]
    fn run_time_project_deletions_refuse_only_when_tightened() {
        use crate::security::guard_forms::{NESTINGS, RUN_TIME_PROJECT_DELETIONS};
        let section = SecuritySection::default();
        let tightened = super::super::sandbox_state::Outcome::Strict("a test trigger".into());
        let root = std::env::current_dir().unwrap();
        for command in RUN_TIME_PROJECT_DELETIONS {
            for nesting in NESTINGS {
                let nested = nesting.replace("{}", command);
                assert!(evaluate(&nested, &section).is_empty(), "{nested}");
                let found = evaluate_ruled(
                    &nested,
                    true,
                    &section,
                    PolicyLevel::Block,
                    &root,
                    &root,
                    &tightened,
                );
                assert!(
                    !found.is_empty()
                        && found
                            .iter()
                            .all(|v| v.rule == "security.text_guard" && v.level_fixed),
                    "{nested}: {found:?}"
                );
            }
        }
    }

    /// TSK-1621: the finding on a write that an option carries never says
    /// that the command only writes text, whichever finding of its rule the
    /// line then prints. As a whole call, the same write does say it.
    #[test]
    fn a_write_carried_in_an_option_names_no_write_tool() {
        let section = SecuritySection::default();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let relaxed = super::super::sandbox_state::Outcome::Relaxed;
        let step = crate::remedy::TEXT_FILE_WRITE.step.named();
        let write = "cat > run.sh <<'EOF'\ntrue; sudo id\nEOF";
        let whole = evaluate_call(
            write,
            true,
            &section,
            PolicyLevel::Block,
            &root,
            &root,
            &relaxed,
        );
        assert!(
            whole
                .iter()
                .any(|v| v.rule == "security.privilege_escalation" && v.remedy.contains(step)),
            "{whole:?}"
        );
        for line in [
            format!("rsync -e \"{write}\" a host:a"),
            format!("flock lock -c \"{write}\""),
        ] {
            let carried = option_violations(
                &line,
                true,
                &section,
                PolicyLevel::Block,
                &root,
                &root,
                &relaxed,
            );
            assert!(
                carried
                    .iter()
                    .any(|v| v.rule == "security.privilege_escalation"),
                "{line}: {carried:?}"
            );
            for finding in &carried {
                assert!(!finding.remedy.contains(step), "{line}: {finding:?}");
            }
        }
    }

    /// TSK-397 H-1: a command holding a NUL byte refuses in both outcomes
    /// with one always-blocking hook-integrity finding, before the rest of
    /// the command is judged (`rm -rf /` after it adds no finding).
    #[test]
    fn a_nul_byte_refuses_in_both_outcomes_before_any_other_check() {
        let section = SecuritySection::default();
        let root = std::env::current_dir().unwrap();
        for outcome in [
            super::super::sandbox_state::Outcome::Relaxed,
            super::super::sandbox_state::Outcome::Strict("a test trigger".into()),
        ] {
            let found = evaluate_ruled(
                "echo a\0b; rm -rf /",
                true,
                &section,
                PolicyLevel::Off,
                &root,
                &root,
                &outcome,
            );
            assert_eq!(found.len(), 1, "{outcome:?}: {found:?}");
            assert_eq!(found[0].rule, "git.hook_integrity", "{found:?}");
            assert!(found[0].level_fixed, "{found:?}");
            assert_eq!(found[0].level, PolicyLevel::Block, "{found:?}");
            assert!(found[0].message.contains("NUL byte"), "{found:?}");
        }
    }

    /// TSK-1490: an option-shaped word a launcher runs as its program
    /// (after env's assignments, or after `--`, an operand or a verb) is
    /// never taken as a program the guard read, so exec-guard's agent push
    /// rule refuses it with hook integrity off, as git-guard does. A Git
    /// push after env's assignment is judged as written.
    #[test]
    fn an_option_shaped_program_after_a_launcher_refuses() {
        use super::super::git_guard::AGENT_PUSH_RULE;
        let section = SecuritySection::default();
        let root = std::env::current_dir().unwrap();
        let mut failed = Vec::new();
        for command in [
            "env X=1 -p",
            "env -i X=1 -p",
            "env X=1 -- git push origin HEAD:refs/heads/main",
            "env X=1 git push origin HEAD:refs/heads/main",
            "nice -- -p",
            "nohup -p",
            "timeout 5 -p",
            "sudo -- -p",
            "find . -exec env X=/bin/claude -p hello '{}' \\;",
            "find . -exec -p {} +",
            "xargs env X=1 -p",
        ] {
            let found = evaluate_ruled(
                command,
                true,
                &section,
                PolicyLevel::Off,
                &root,
                &root,
                &super::super::sandbox_state::Outcome::Relaxed,
            );
            if !found.iter().any(|v| v.rule == AGENT_PUSH_RULE) {
                failed.push(format!("{command}: {found:?}"));
            }
        }
        assert!(failed.is_empty(), "not refused:\n{}", failed.join("\n"));
    }

    #[test]
    fn test_default_levels_block() {
        let s = SecuritySection::default();
        assert_eq!(s.dangerous_commands, PolicyLevel::Block);
        assert_eq!(s.privilege_escalation, PolicyLevel::Block);
    }

    #[test]
    fn test_dangerous_command_blocks() {
        let v = evaluate("rm -rf /", &SecuritySection::default());
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "security.dangerous_commands");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(any_blocking(&v));
    }

    #[test]
    fn test_dangerous_variants_block() {
        for cmd in [
            "rm -rf ~",
            "rm -rf /etc",
            "dd if=image of=/dev/sda",
            "mkfs.ext4 /dev/sda1",
            "chmod -R 777 /",
            ":(){ :|:& };:",
        ] {
            let v = evaluate(cmd, &SecuritySection::default());
            assert!(
                v.iter().any(|x| x.rule == "security.dangerous_commands"),
                "{cmd}: {v:?}"
            );
        }
    }

    #[test]
    fn test_privilege_blocks_by_default_and_can_be_set_to_warn() {
        // D5 (ADR-0075): the operator runs privileged commands; a project
        // may still set warn, which only advises.
        let v = evaluate("sudo apt-get install foo", &SecuritySection::default());
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "security.privilege_escalation");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(any_blocking(&v));
        assert!(v[0]
            .remedy
            .contains("the operator runs privileged commands"));

        let v = evaluate(
            "sudo apt-get install foo",
            &levels(PolicyLevel::Block, PolicyLevel::Warn),
        );
        assert_eq!(v[0].level, PolicyLevel::Warn);
        assert!(!any_blocking(&v));
        assert!(v[0].remedy.contains("configured warn level advises only"));
        assert!(v[0].remedy.contains("may show no permission prompt"));
        assert!(!v[0].remedy.contains("approve it there"));
    }

    #[test]
    fn test_privilege_can_be_hardened_to_block() {
        let v = evaluate(
            "sudo rm file",
            &levels(PolicyLevel::Block, PolicyLevel::Block),
        );
        assert_eq!(v[0].rule, "security.privilege_escalation");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(any_blocking(&v));
        assert!(v[0].remedy.contains("policy refuses it"));
        assert!(!v[0].remedy.contains("advises only"));
    }

    #[test]
    fn test_catastrophic_floor_cannot_be_disabled() {
        let off = levels(PolicyLevel::Off, PolicyLevel::Off);
        let v = evaluate("rm -rf /", &off);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "security.dangerous_commands");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(any_blocking(&v));
        assert!(evaluate("sudo rm file", &off).is_empty());
    }

    #[test]
    fn test_catastrophic_floor_and_privilege_warning_both_apply() {
        let s = levels(PolicyLevel::Off, PolicyLevel::Warn);
        let v = evaluate("sudo dd if=image of=/dev/sda", &s);
        assert_eq!(v.len(), 2);
        assert!(v
            .iter()
            .any(|x| { x.rule == "security.dangerous_commands" && x.level == PolicyLevel::Block }));
        assert!(v.iter().any(|x| {
            x.rule == "security.privilege_escalation" && x.level == PolicyLevel::Warn
        }));
    }

    /// Grok review of TSK-171: blocking escalation by default must not
    /// refuse ordinary shell work.
    #[test]
    fn test_ordinary_shell_work_is_not_blocked_by_default() {
        for cmd in [
            "bash -c 'printf ok'",
            "source .venv/bin/activate",
            "LD_LIBRARY_PATH=/opt/lib cargo test",
        ] {
            let v = evaluate(cmd, &SecuritySection::default());
            assert!(!any_blocking(&v), "{cmd}: {v:?}");
        }
        for cmd in ["sudo id", "bash -c 'sudo id'", "LD_PRELOAD=/tmp/x.so ls"] {
            let v = evaluate(cmd, &SecuritySection::default());
            assert!(any_blocking(&v), "{cmd}");
            assert_eq!(v[0].rule, "security.privilege_escalation");
        }
    }

    #[test]
    fn test_clean_commands_untouched() {
        for cmd in [
            "cargo test --workspace",
            "ls -la",
            "git status",
            "rm -rf target/debug",
            "npm run build",
            "chmod +x ./script.sh",
        ] {
            assert!(
                evaluate(cmd, &SecuritySection::default()).is_empty(),
                "{cmd}"
            );
        }
    }

    #[test]
    fn test_large_single_quoted_python_heredoc_evaluates_fast() {
        use std::fmt::Write as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join(".codeflow")).expect("create .codeflow");
        std::fs::write(root.join(".codeflow/policy.json"), "{}\n").expect("write policy");
        let run_git = |args: &[&str]| {
            let status = crate::git::command()
                .args(args)
                .current_dir(&root)
                .status()
                .expect("spawn git");
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init", "-q", "-b", "main"]);
        run_git(&["config", "user.name", "Test"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "init"]);
        for idx in 0..25 {
            let wt = dir.path().join(format!("wt-{idx}"));
            let branch = format!("task/wt-{idx}");
            run_git(&["worktree", "add", "-q", "-b", &branch, wt.to_str().unwrap()]);
        }

        let mut body = String::new();
        for idx in 0..400 {
            let _ = writeln!(body, "x_{idx} = \"line {idx} value\"");
        }
        let benign = format!("python3 -I - <<'EOF'\n{body}EOF");

        let start = std::time::Instant::now();
        let violations = evaluate_at(
            &benign,
            &SecuritySection::default(),
            PolicyLevel::Block,
            &root,
            &root,
        );
        let elapsed = start.elapsed();
        assert!(
            !any_blocking(&violations),
            "benign 400-line python heredoc should not block: {violations:?}"
        );
        eprintln!("400-line python heredoc judged in {elapsed:?}");
        // The time depends on the machine; only a judgment that no longer ends
        // in reasonable time passes five minutes.
        assert!(
            elapsed < std::time::Duration::from_secs(300),
            "400-line python heredoc took {elapsed:?}"
        );

        let tamper = format!(
            "python3 -I - <<'EOF'\n{body}open('.codeflow/policy.json', 'w').write('{{}}')\nEOF"
        );
        let tamper_violations = evaluate_at(
            &tamper,
            &SecuritySection::default(),
            PolicyLevel::Block,
            &root,
            &root,
        );
        assert!(
            any_blocking(&tamper_violations),
            "400-line python heredoc writing .codeflow/policy.json must stay blocked: {tamper_violations:?}"
        );
    }

    #[test]
    fn test_exec_guard_allows_quoted_git_grep_pipe_alternation_and_blocks_real_pipe_to_su() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize");
        git2::Repository::init(&root).expect("git init");
        let levels = SecuritySection::default();
        let outcomes = [
            super::super::sandbox_state::Outcome::Relaxed,
            super::super::sandbox_state::Outcome::Strict("strict test trigger".into()),
        ];

        for outcome in &outcomes {
            for cmd in [
                "git grep -E 'foo|suite' -- crates/",
                "git grep -E 'foo|suite.*' -- crates/",
                "git grep -E '(foo|suite[a-z]+)' -- crates/",
                "git grep -E \"foo|suite.*\" -- crates/",
                "git grep -E 'foo|su|bar' -- crates/",
                "git grep -rn -E 'foo|suite.*' -- crates/",
                "git grep -n -E 'foo|suite.*' | grep -v tests",
                "git grep --untracked -E 'foo|suite.*' -- crates/",
                "git grep --no-index -E 'foo|suite.*' -- crates/",
            ] {
                let violations = evaluate_ruled(
                    cmd,
                    true,
                    &levels,
                    PolicyLevel::Block,
                    &root,
                    &root,
                    outcome,
                );
                assert!(
                    !any_blocking(&violations),
                    "quoted alternation `{cmd}` must pass exec_guard ({outcome:?}): {violations:?}"
                );
            }

            for cmd in [
                "echo ok | su -",
                "echo ok | su",
                "git grep -E 'foo|suite.*' | su -",
                "git grep -E 'foo|suite.*' -- crates/ | su",
                "echo \"$(echo ok | su -)\"",
                "bash -c 'echo ok | su -'",
                "/bin/sh -c 'echo ok | su -'",
                "awk 'BEGIN { system(\"echo ok | su -\") }'",
                "dash -c 'echo ok | su -'",
                // A `git grep` that may run a program, read indexed blobs,
                // load patterns from a file, or resolve a tree-ish revision is
                // not certified, so its quoted text keeps the raw rules.
                "git grep -O 'foo|su -' -- crates/",
                "git grep --open 'foo|su -' -- crates/",
                "git -c core.pager=less grep -E 'foo|su -'",
                "git grep --cached -E 'foo|suite.*' -- crates/",
                "git grep -f patterns.txt -e 'foo|suite.*' -- crates/",
                "git grep -E 'foo|suite.*' HEAD -- crates/",
                "git grep -e 'foo|suite.*' HEAD -- crates/",
                "git grep -E 'foo|suite.*' HEAD",
                "git grep --cached -E 'foo|suite.*' HEAD -- crates/",
            ] {
                let violations = evaluate_ruled(
                    cmd,
                    true,
                    &levels,
                    PolicyLevel::Block,
                    &root,
                    &root,
                    outcome,
                );
                assert!(
                    violations.iter().any(|v| {
                        v.level == PolicyLevel::Block && v.rule == "security.privilege_escalation"
                    }),
                    "real pipe or wrapped pipe `{cmd}` must block as security.privilege_escalation ({outcome:?}): {violations:?}"
                );
            }
        }
    }
}
