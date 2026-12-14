//! `git-guard` — the `PreToolUse` shell hook (charter §3.3, §6.1 plane 2).
//!
//! Intercepts git operations the client-side git hooks can't reach:
//! force-push / push / delete against protected branches, hard reset on a
//! protected branch, checkout-and-commit dodges, raw merges on protected,
//! and AI attribution or emoji in `gh pr create` and `gh pr edit` bodies
//! (charter §6.4, AC #13). Every rule reads its level from `policy.json.git` — the guard
//! gives instant in-session feedback; CI + remote protection stay the hard
//! line (D19).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::security::git::{self, ConfigKind, GLOBAL_VALUE_OPTIONS};
use crate::security::pattern::is_path_targeted;
use crate::security::shell_lex::{
    leading_word, leading_word_written, skip_leading, skip_leading_written, LeadingWord, Taker,
};

use super::git_target::{
    self, assignment, expand_word, flat_top_level, has_substitution, host_absolute, host_path,
    join_path, launcher_env, map_top_level, substitution_placeholder, Cwd, Join, ShellState, Val,
    GIT_LOCATION_VARS, SUBSTITUTED, SUBSTITUTED_BARE,
};
use super::policy::{GitPolicy, PolicyLevel};
use super::{standards, Violation, HUMAN_OVERRIDE_ENV, INTEGRATE_TOKEN_ENV};
use crate::root_checkout::RootCheckout;

pub(crate) mod line_home;
mod path_writers;
mod runners;

/// Resolves a `gh pr merge <target>` argument (a PR number, URL, or branch;
/// empty means the current branch's PR) to its base branch name, when it can
/// be determined. Returns `None` on any doubt — an unreachable API, an
/// unrecognized argument — so the guard blocks conservatively. The CLI wires a
/// bounded `gh pr view` implementation; tests inject a stub.
pub type PrBaseLookup<'a> = Option<&'a dyn Fn(&str) -> Option<String>>;

/// A repository location a git op was moved to by `cd`, `-C`, `--git-dir` or
/// `GIT_DIR`: a path relative to the session cwd, or absolute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retarget<'s> {
    /// The path, relative to the session cwd or absolute.
    pub path: &'s str,
    /// `true` when the path names a git directory (`--git-dir`, `GIT_DIR`)
    /// rather than a directory inside a working tree.
    pub git_dir: bool,
}

/// What the resolver reads from a retargeted repository.
#[derive(Debug, Clone)]
pub struct TargetRepo {
    /// The branch checked out there (empty on a detached HEAD).
    pub branch: String,
    /// The repository's own git policy, or `None` when it is the session
    /// repository (same common git dir), whose policy is already in force. A
    /// repository with no policy file carries the defaults, which protect
    /// `main` and `master`.
    pub policy: Option<GitPolicy>,
    /// The repository's root checkout when the location is one, judged by
    /// its own policy; `None` in a linked worktree (TSK-165).
    pub root: Option<RootCheckout>,
    /// Whether its git directory is on a case-insensitive filesystem
    /// ([`super::repo::case_insensitive_git_dir`]), so a ref name with a
    /// non-ASCII byte may name another ref there (TSK-381 SF-5).
    pub case_insensitive: bool,
}

/// Resolves a retargeted repository location to its branch and policy, so a
/// git op aimed at another repository is judged by *that* repository's
/// branch and rules, not the session's (charter §6.1; TSK-112). `None` means
/// the repository could not be read; the guard then keeps its earlier
/// reading, which includes the session branch and policy, and says so (SPC-013
/// planning resolution 13). The CLI wires a git2 reader; tests inject a stub.
pub type DirTargetLookup<'a> = Option<&'a dyn Fn(&Retarget<'_>) -> Option<TargetRepo>>;

/// An alias lookup for a git subcommand that is not a git builtin (TSK-112).
#[derive(Debug, Clone, Copy)]
pub struct AliasQuery<'s> {
    /// Where git would run: `None` for the session's working directory.
    pub target: Option<Retarget<'s>>,
    /// The command's own `-c <name>=<value>` settings, in order. They can
    /// define the alias or an `include.path` that does.
    pub config: &'s [String],
    /// The configuration variables the command's launchers and
    /// assignments give Git or take from it, over the guard's own
    /// environment; a NUL value removes one (TSK-1456). Empty for a
    /// command Git runs in the guard's environment.
    pub environment: &'s BTreeMap<String, String>,
    /// The subcommand as written.
    pub name: &'s str,
}

/// What an alias lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasAnswer {
    /// No `alias.<name>` is set: git runs no alias.
    NotAlias,
    /// The alias value, as `git config --get` prints it.
    Expansion(String),
    /// The configuration could not be read; the reason.
    Unreadable(String),
}

/// Resolves a git alias the way git reads it: `git config --get
/// alias.<name>` in the target repository with the command's own `-c`
/// settings, so `include.path` and conditional includes apply. The CLI wires
/// [`read_alias`]; tests inject a stub. `None` resolves nothing, so any
/// subcommand that is not a builtin is unclassifiable.
pub type AliasLookup<'a> = Option<&'a dyn Fn(&AliasQuery<'_>) -> AliasAnswer>;

/// Resolves a branch expression where the command would run (`None` for the
/// session's working directory) to a branch name, or says why it cannot.
pub type BranchLookup<'a> =
    Option<&'a dyn Fn(Option<&Retarget<'_>>, &str) -> Result<String, String>>;

/// Resolve a branch expression the way `git branch`, `git checkout -B` and
/// `git switch -C` read a branch name, by running
/// `git check-ref-format --branch` where the command would run (`target`,
/// relative to `cwd`). It expands `@{-N}` and `<branch>@{upstream}` to the
/// local branch they name; an expression git cannot expand is an error.
///
/// # Errors
///
/// When git cannot run or cannot expand the expression.
pub fn read_branch_name(
    cwd: &std::path::Path,
    target: Option<&Retarget<'_>>,
    name: &str,
) -> Result<String, String> {
    let mut cmd = crate::git::command();
    cmd.current_dir(cwd).stdin(std::process::Stdio::null());
    match target {
        Some(t) if t.git_dir => {
            cmd.arg(format!("--git-dir={}", t.path));
        }
        Some(t) => {
            cmd.arg("-C").arg(t.path);
        }
        None => {}
    }
    cmd.args(["check-ref-format", "--branch", name]);
    match cmd.output() {
        // OS text rule (issue 79): the name is judged against protected
        // branch globs. One that is not valid UTF-8 reads as the sentinel
        // every branch rule treats as protected, as the hook plane does.
        Ok(out) if out.status.success() => match std::str::from_utf8(&out.stdout) {
            Err(_) => Ok(crate::hooks::policy::NON_UTF8_BRANCH.to_string()),
            Ok(text) => {
                let name = text.strip_suffix('\n').unwrap_or(text);
                if name.starts_with('-')
                    || !git2::Reference::is_valid_name(&format!("refs/heads/{name}"))
                {
                    Err("git check-ref-format --branch returned an invalid branch name".into())
                } else {
                    Ok(name.to_string())
                }
            }
        },
        Ok(out) => Err(format!(
            "`git check-ref-format --branch` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(e) => Err(format!("git could not run: {e}")),
    }
}

/// Read `alias.<name>` through the shared effective-configuration reader.
/// Missing keys are distinct from configuration the reader cannot verify.
#[must_use]
pub fn read_alias(cwd: &std::path::Path, query: &AliasQuery<'_>) -> AliasAnswer {
    let mut globals = Vec::new();
    match query.target {
        Some(t) if t.git_dir => {
            globals.push(format!("--git-dir={}", t.path));
        }
        Some(t) => {
            globals.extend(["-C".into(), t.path.into()]);
        }
        None => {}
    }
    for setting in query.config {
        globals.extend(["-c".into(), setting.clone()]);
    }
    match crate::security::git_config::read(cwd, &globals, query.environment) {
        Ok(config) => match config.get(&format!("alias.{}", query.name.to_ascii_lowercase())) {
            Ok(Some(value)) => AliasAnswer::Expansion(value.into()),
            Ok(None) => AliasAnswer::NotAlias,
            Err(reason) => AliasAnswer::Unreadable(reason),
        },
        Err(reason) => AliasAnswer::Unreadable(reason),
    }
}

/// Read a retargeted repository for the guard: its branch and, unless it
/// shares the session repository's common git dir (`session_common`), its own
/// effective git policy, which is the defaults when it has no policy file.
/// A relative `spec.path` is taken from `cwd`. A git-dir spec opens exactly
/// that git directory, as git does with `--git-dir`/`GIT_DIR`; any other
/// path is discovered upward, as `-C` and `cd` are. `None` when the path or
/// its repository state cannot be resolved. The caller treats that answer as
/// unknown and refuses mutations regardless of the session policy.
#[must_use]
pub fn read_target(
    cwd: &std::path::Path,
    session_common: Option<&std::path::Path>,
    spec: &Retarget<'_>,
) -> Option<TargetRepo> {
    let p = std::path::Path::new(spec.path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    if crate::absence::proven_absent(&abs).ok()? {
        return None;
    }
    let repo = if spec.git_dir {
        git2::Repository::open_ext(
            &abs,
            git2::RepositoryOpenFlags::NO_SEARCH,
            std::iter::empty::<&std::ffi::OsStr>(),
        )
        .ok()?
    } else {
        let start = if abs.file_name().is_some_and(|n| n == ".git") {
            abs.parent()
                .map_or(abs.clone(), std::path::Path::to_path_buf)
        } else {
            abs
        };
        super::repo::open(&start).ok()??
    };
    // Empty on a detached HEAD, which no branch rule protects.
    let branch = super::repo::current_branch(&repo).ok()?;
    let same = if let Some(common) = session_common {
        if same_path(common, repo.commondir()).ok()? {
            let session = super::repo::open(cwd).ok()?;
            match session
                .as_ref()
                .and_then(git2::Repository::workdir)
                .zip(repo.workdir())
            {
                Some((session, target)) => same_path(session, target).ok()?,
                None => false,
            }
        } else {
            false
        }
    } else {
        false
    };
    let policy = if same {
        None
    } else {
        Some(
            super::landed_policy::load(repo.workdir().unwrap_or(repo.path()))
                .ok()?
                .policy
                .git,
        )
    };
    let root = if let Some(dir) = repo
        .workdir()
        .filter(|_| crate::root_checkout::is_root_checkout(&repo))
    {
        let authority = super::landed_policy::load(dir).ok()?;
        RootCheckout::read(&repo, &authority.policy.git).ok()?
    } else {
        None
    };
    Some(TargetRepo {
        branch,
        policy,
        root,
        case_insensitive: super::repo::case_insensitive_git_dir(repo.commondir()),
    })
}

fn same_path(a: &std::path::Path, b: &std::path::Path) -> std::io::Result<bool> {
    Ok(a.canonicalize()? == b.canonicalize()?)
}

/// Parsed `PreToolUse` hook payload (the fields the guard reads).
///
/// Claude and Codex send `snake_case` (`tool_name`, `tool_input`). Grok Build
/// sends `camelCase` (`toolName`, `toolInput`) with shell tool
/// `run_terminal_command`, and since 1.0.46 each field under both spellings;
/// [`HookPayload::parse`] folds the spellings into one.
#[derive(Debug, Deserialize)]
pub struct HookPayload {
    #[serde(default)]
    pub tool_name: String,
    #[serde(default)]
    pub tool_input: ToolInput,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

/// `tool_input` for shell invocations.
#[derive(Debug, Default, Deserialize)]
pub struct ToolInput {
    #[serde(default)]
    pub command: Option<String>,
    /// Claude Code's unsandboxed retry flag, as sent (verified on Claude
    /// Code 2.1.312, TSK-397 design D Part B).
    #[serde(default, rename = "dangerouslyDisableSandbox")]
    pub dangerously_disable_sandbox: Option<serde_json::Value>,
}

impl ToolInput {
    /// Whether the call asks to run outside the sandbox. An absent field,
    /// `null` and `false` do not ask; any other value does (`true`, a
    /// number, a string, an object or an array), so a value of another type
    /// tightens rather than passes.
    #[must_use]
    pub fn sandbox_retry(&self) -> bool {
        self.dangerously_disable_sandbox
            .as_ref()
            .is_some_and(|value| !value.is_null() && value != &serde_json::Value::Bool(false))
    }
}

/// Why a hook payload was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    /// The input is not a JSON object, or a field the guard reads has the
    /// wrong type: the harness entry that runs the guard did not pass the
    /// payload through unchanged. The payload ignores fields it does not
    /// read, so these are the only ways a payload fails.
    Malformed(String),
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "not a JSON hook payload: {why}"),
        }
    }
}

impl HookPayload {
    /// Parse the hook JSON from stdin.
    ///
    /// # Errors
    ///
    /// [`PayloadError::Malformed`] when the input is not a JSON object or a
    /// field the guard reads has the wrong type; the message names the field.
    pub fn parse(json: &str) -> Result<Self, PayloadError> {
        let mut value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| PayloadError::Malformed(e.to_string()))?;
        let Some(object) = value.as_object_mut() else {
            return Err(PayloadError::Malformed(format!(
                "a JSON {} where an object belongs",
                json_kind(&value)
            )));
        };
        // One field under two spellings: equal values are one field; values
        // that disagree name two calls, and reading either one could judge a
        // command other than the one the harness runs.
        for (snake, camel) in [("tool_name", "toolName"), ("tool_input", "toolInput")] {
            if let Some(camel_value) = object.remove(camel) {
                match object.get(snake) {
                    Some(snake_value) if *snake_value != camel_value => {
                        return Err(PayloadError::Malformed(format!(
                            "fields `{snake}` and `{camel}` disagree"
                        )));
                    }
                    Some(_) => {}
                    None => {
                        object.insert(snake.to_string(), camel_value);
                    }
                }
            }
        }
        if let Some((field, expected, found)) = wrong_field_type(&value) {
            return Err(PayloadError::Malformed(format!(
                "field `{field}` is a JSON {found} where {expected} belongs"
            )));
        }
        serde_json::from_value(value).map_err(|e| PayloadError::Malformed(e.to_string()))
    }

    /// The command to evaluate when this is a shell tool call.
    /// Claude exposes `PowerShell` as a distinct tool on native Windows; Codex
    /// currently sends the same command shape under its shell hook; Grok Build
    /// sends `run_terminal_command` (aliased from `Bash` in matchers).
    #[must_use]
    pub fn shell_command(&self) -> Option<&str> {
        if matches!(
            self.tool_name.as_str(),
            "Bash" | "PowerShell" | "run_terminal_command"
        ) {
            self.tool_input.command.as_deref()
        } else {
            None
        }
    }
}

/// The first field the guard reads whose value has the wrong type, as
/// (field, expected, found). `null` stands for an absent optional field.
fn wrong_field_type(
    value: &serde_json::Value,
) -> Option<(&'static str, &'static str, &'static str)> {
    use serde_json::Value;
    let field = |names: &[&str]| names.iter().find_map(|name| value.get(*name));
    if let Some(name) = field(&["tool_name", "toolName"]) {
        if !name.is_string() {
            return Some(("tool_name", "a string", json_kind(name)));
        }
    }
    if let Some(input) = field(&["tool_input", "toolInput"]) {
        match input {
            Value::Object(_) => {
                if let Some(command) = input.get("command") {
                    if !(command.is_string() || command.is_null()) {
                        return Some(("tool_input.command", "a string", json_kind(command)));
                    }
                }
            }
            other => return Some(("tool_input", "an object", json_kind(other))),
        }
    }
    if let Some(cwd) = value.get("cwd") {
        if !(cwd.is_string() || cwd.is_null()) {
            return Some(("cwd", "a string", json_kind(cwd)));
        }
    }
    None
}

fn json_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Evaluation context for a guard run.
pub struct GuardContext<'a> {
    /// The `git` policy section in force.
    pub policy: &'a GitPolicy,
    /// Branch checked out where the command will run (empty when unknown).
    pub current_branch: &'a str,
    /// `true` when the `codeflow integrate` gate-context token is present —
    /// the sanctioned local merge path (charter §6.2). Note: `HUMAN_OVERRIDE`
    /// is deliberately NOT a field here — the Claude layer never honors it
    /// (ADR-0007); an agent does not get to claim humanity.
    pub integrate_token: bool,
    /// How to resolve a `gh pr merge` target to its base branch (injected).
    pub pr_base_lookup: PrBaseLookup<'a>,
    /// How to resolve a retargeted repository (`-C`/`--git-dir`/`GIT_DIR`/
    /// `cd`) to its branch and policy (injected). `None` disables cross-repo
    /// resolution and the guard evaluates against `current_branch` — the
    /// behavior in unit tests that do not exercise retargeting.
    pub dir_target_lookup: DirTargetLookup<'a>,
    /// How to resolve a subcommand that is not a git builtin to the alias it
    /// names (injected). `None` leaves every such subcommand unclassifiable.
    pub alias_lookup: AliasLookup<'a>,
    /// Read-only local-work proof for the command's actual repository.
    pub discard_lookup: DiscardLookup<'a>,
    /// How to resolve a branch expression (`@{-1}`, `x@{upstream}`) to the
    /// branch git would change in the targeted repository (injected).
    /// `None` leaves every such expression unresolved, which refuses.
    pub branch_lookup: BranchLookup<'a>,
    /// The session's root checkout, when the command runs in one: a commit
    /// there off its root branch is judged by `git.root_checkout_commits`
    /// (TSK-165). `None` in a linked worktree.
    pub root_checkout: Option<&'a RootCheckout>,
}

/// The outcome of one guard run.
#[derive(Debug, Default)]
pub struct Evaluation {
    /// Rule violations; block-level ones deny the command.
    pub violations: Vec<Violation>,
    /// Disclosures that accompany the verdict, such as a git op whose target
    /// repository could not be resolved, each with the step that clears it.
    pub notes: Vec<crate::remedy::Finding>,
}

/// Evaluate a Bash command against the git policy.
///
/// Returns all violations found; the caller maps block-level violations to
/// exit 2 (deny) and warn-level to stderr advice.
#[must_use]
pub fn evaluate(command: &str, ctx: &GuardContext<'_>) -> Vec<Violation> {
    evaluate_report(command, ctx).violations
}

/// Evaluate a Bash command and return the violations with the notes that
/// disclose how the verdict was reached.
#[must_use]
pub fn evaluate_report(command: &str, ctx: &GuardContext<'_>) -> Evaluation {
    match std::env::current_dir() {
        Ok(cwd) => evaluate_report_at(command, ctx, &cwd),
        Err(error) => Evaluation {
            violations: vec![Violation::always_blocking(
                "git.policy_authority",
                format!("cannot read the working directory: {error}"),
                "run the command from an existing readable checkout",
            )],
            notes: Vec::new(),
        },
    }
}

/// Evaluate a command using the tool payload's working directory for paths.
#[must_use]
pub fn evaluate_report_at(command: &str, ctx: &GuardContext<'_>, cwd: &Path) -> Evaluation {
    evaluate_report_with_runners(command, ctx, cwd, true)
}

thread_local! {
    /// Prospective checkouts exist only while judging this command line.
    static PLANNED_CHECKOUTS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct PlannedCheckouts(Vec<PathBuf>);
impl PlannedCheckouts {
    fn enter() -> Self {
        Self(PLANNED_CHECKOUTS.with(|paths| std::mem::take(&mut *paths.borrow_mut())))
    }
}
impl Drop for PlannedCheckouts {
    fn drop(&mut self) {
        PLANNED_CHECKOUTS.with(|paths| *paths.borrow_mut() = std::mem::take(&mut self.0));
    }
}

/// Existing ancestors resolve physically; missing suffixes use the volume's
/// comparison rule. The same normalization is used for roots and operands.
pub(crate) fn prospective_path(path: &Path) -> Result<PathBuf, String> {
    let path = super::edit_guard::normalized(path, true).map_err(|e| e.to_string())?;
    let ancestor = path
        .ancestors()
        .find(|p| crate::absence::is_kind(p, true) != Some(false))
        .unwrap_or(&path);
    // Read-only probe on an existing component. No file is created by a guard.
    let insensitive = ancestor
        .ancestors()
        .find_map(|p| {
            let name = p.file_name()?.to_str()?;
            let alternate = if name.to_uppercase() == name {
                name.to_lowercase()
            } else {
                name.to_uppercase()
            };
            if alternate == name {
                return None;
            }
            let other = p.with_file_name(alternate);
            match crate::absence::metadata_optional(&other) {
                Ok(Some(metadata)) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt as _;
                        Some(
                            crate::absence::metadata_optional(p).map_or(true, |original| {
                                original.is_none_or(|original| {
                                    original.dev() == metadata.dev()
                                        && original.ino() == metadata.ino()
                                })
                            }),
                        )
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = metadata;
                        Some(true)
                    }
                }
                Ok(None) => Some(false),
                Err(_) => Some(true),
            }
        })
        .unwrap_or(true);
    if insensitive {
        path.to_str()
            .map(|text| PathBuf::from(super::repo::folded_ref_name(text)))
            .ok_or_else(|| "cannot compare a non-UTF-8 prospective checkout path".into())
    } else {
        Ok(path)
    }
}

/// Worktree destinations are relative to Git's command directory.
pub(crate) fn planned_worktrees(words: &[String], cwd: &Path) -> Vec<PathBuf> {
    let Some((program, args)) = strip_launchers(words) else {
        return Vec::new();
    };
    if basename(program) != "git" {
        return Vec::new();
    }
    let Some(("worktree", rest)) = git_subcommand(args) else {
        return Vec::new();
    };
    let mut dir = launcher_effects(words)
        .0
        .iter()
        .fold(cwd.to_path_buf(), |dir, value| {
            integrity_shell_path(value, &dir)
        });
    let mut at = 0;
    while at < args.len() && args[at] != "worktree" {
        if args[at] == "-C" {
            if let Some(value) = args.get(at + 1) {
                dir = integrity_shell_path(value, &dir);
            }
            at += 1;
        }
        at += 1;
    }
    let Some(action) = rest.first() else {
        return Vec::new();
    };
    if !matches!(action.as_str(), "add" | "move") {
        return Vec::new();
    }
    let mut operands = Vec::new();
    let mut args = rest[1..].iter();
    while let Some(arg) = args.next() {
        if arg == "--reason"
            || (arg.starts_with('-')
                && !arg.starts_with("--")
                && arg[1..]
                    .find(['b', 'B'])
                    .is_some_and(|at| at + 2 == arg.len()))
        {
            args.next();
        } else if arg == "--" {
            operands.extend(args);
            break;
        } else if !arg.starts_with('-') {
            operands.push(arg);
        }
    }
    let mut paths: Vec<_> = operands
        .into_iter()
        .take(if action == "move" { 2 } else { 1 })
        .filter(|word| !unresolved_word(word) && !has_glob(word))
        .map(|word| dir.join(word))
        .collect();
    if action == "move" && paths.len() == 2 {
        if let Some(name) = paths[0].file_name() {
            // Git appends the source basename when the destination is a
            // directory. Keep both outcomes, including directories made earlier.
            paths.push(paths[1].join(name));
        }
    }
    paths
}

/// Judge an interpreter path against checkouts created earlier on this line.
pub(crate) fn planned_path_integrity(path: &Path, roots: &[PathBuf]) -> Option<String> {
    roots.iter().find_map(|root| {
        let (Ok(path), Ok(root)) = (prospective_path(path), prospective_path(root)) else {
            return Some("cannot compare prospective checkout paths".into());
        };
        if root.starts_with(&path) {
            return Some(format!("the prospective checkout `{}`", root.display()));
        }
        let relative = path.strip_prefix(root).ok()?;
        let relative = crate::portable_path::slashed(relative);
        enforcement_text(&relative)
            .or_else(|| integrity_target(&relative))
            .map(str::to_owned)
    })
}

/// Distinguish an unread output operand from unread data sent to a known file.
fn unresolved_writer_word<'a>(
    tokens: &[String],
    redirects: &Redirects,
    unresolved: &'a [String],
    line: &str,
) -> Option<&'a str> {
    if unresolved.is_empty() {
        return None;
    }
    let mut targets = redirects.targets.clone();
    targets.extend(redirects.unread.iter().cloned());
    if let Some((program, args)) = strip_launchers(tokens) {
        let name = crate::security::unresolved::writer_name(program);
        if let Some(effects) = crate::security::unresolved::writer_effects(name, args, &[]) {
            targets.extend(effects.writes);
            targets.extend(effects.read.dirs);
            if let Some(copy) = effects.copy {
                targets.extend(copy.dest);
                if name == "mv" {
                    targets.extend(copy.sources);
                }
            }
            if let Some(places) = effects.places {
                targets.extend(places.dirs);
            }
        } else if matches!(name, "sed" | "find") {
            if let UnknownDirUse::Words(words) = unknown_dir_use(name, args, line) {
                targets.extend(words);
            }
        } else if WRITING_PROGRAMS.contains(&name) {
            // Preserve each operand whole. Splitting it into text words loses
            // the identity of command substitutions in deletion operands.
            targets.extend(args.iter().cloned());
        } else if let UnknownDirUse::Words(words) = unknown_dir_use(name, args, line) {
            targets.extend(words);
        }
    }
    unresolved.iter().find_map(|word| {
        let decoded = command_argv(word);
        decoded
            .iter()
            .any(|value| {
                targets
                    .iter()
                    .any(|target| canonical_text(target).contains(&canonical_text(value)))
            })
            .then_some(word.as_str())
    })
}

#[allow(clippy::too_many_lines)] // The position-scoped prospective paths and writer checks advance together.
fn expanded_integrity(
    command: &str,
    cwd: &Path,
    level: PolicyLevel,
    run: &RunDirs,
) -> Vec<Violation> {
    let _planned = PlannedCheckouts::enter();
    let mut violations = Vec::new();
    for step in crate::security::composed::paths::writer_commands(
        command,
        cwd,
        line_home::home().as_deref(),
    ) {
        PLANNED_CHECKOUTS.with(|paths| paths.borrow_mut().clone_from(&step.checkouts));
        let dirs = step.cwd.as_ref().map_or_else(
            || Cwd::Unknown("unresolved shell directory".into()),
            |dir| {
                let name = crate::git::GitName::from_os_str(dir.as_os_str());
                match name.rule_text() {
                    Ok(text) => Cwd::Paths(vec![text.to_owned()]),
                    Err(error) => Cwd::Unknown(error.to_string()),
                }
            },
        );
        // Keep the resolved parent operands intact. The generic expander can
        // remove an unread substitution while visiting its executable body;
        // that must never certify the parent writer. Shell wrappers already
        // have position-scoped bodies from the shared reader.
        let segments = if script_reader(&command_argv(&step.text)).is_some() {
            vec![step.text.clone()]
        } else {
            let mut segments = vec![step.text.clone()];
            add_unique(&mut segments, expand_shell_commands(&step.text).segments);
            segments
        };
        for segment in segments {
            let mut tokens = shell_tokens(&segment);
            strip_reserved_words(&mut tokens);
            let redirects = redirect_writes(&segment);
            let here = step.cwd.as_deref().unwrap_or(cwd);
            if let Some((program, _)) = strip_launchers(&tokens) {
                if program == "__unresolved_shell_code" {
                    violations.push(hook_integrity_violation(
                        level,
                        format!(
                            "cannot verify shell input code: {}",
                            step.unresolved.join(", ")
                        ),
                    ));
                    continue;
                }
                if prospective_alias_unknown(&tokens) {
                    violations.push(hook_integrity_violation(
                        level,
                        "cannot verify prospective worktrees through a Git alias".into(),
                    ));
                }
            }
            if !step.links.is_empty()
                && (!read_only_program(&tokens) || !redirects.targets.is_empty())
            {
                for word in tokens.iter().chain(redirects.targets.iter()) {
                    for value in crate::security::arguments::argument_values(word) {
                        let paths = match crate::security::composed::paths::linked_paths(
                            value,
                            here,
                            &step.links,
                        ) {
                            Ok(paths) => paths,
                            Err(why) => {
                                violations.push(hook_integrity_violation(level, why));
                                continue;
                            }
                        };
                        for path in paths {
                            let name = crate::git::GitName::from_os_str(path.as_os_str());
                            if let Ok(path) = name.rule_text() {
                                // Reuse the ordinary writer judgment on each possible
                                // alias target, including prospective worktrees.
                                let mapped = tokens
                                    .iter()
                                    .map(|w| {
                                        if w == word {
                                            format!(
                                                "{}{path}",
                                                word.strip_suffix(value).unwrap_or("")
                                            )
                                        } else {
                                            w.clone()
                                        }
                                    })
                                    .collect::<Vec<_>>();
                                let mut writes = redirect_writes(&segment);
                                for target in &mut writes.targets {
                                    if target == word {
                                        path.clone_into(target);
                                    }
                                }
                                if let Some(v) = integrity_write_in_dirs(
                                    &mapped, &writes, level, cwd, &dirs, &segment, run,
                                ) {
                                    violations.push(v);
                                }
                            }
                        }
                    }
                }
            }
            if redirects.targets.is_empty()
                && redirects.unread.is_empty()
                && strip_launchers(&tokens).is_some_and(|(program, _)| {
                    matches!(
                        program,
                        "cd" | "chdir" | "pushd" | "popd" | "true" | "false" | "eval"
                    ) || script_reader(&command_argv(&segment))
                        .is_some_and(|(name, _)| is_shell(name))
                })
            {
                continue;
            }
            if let Some(word) =
                unresolved_writer_word(&tokens, &redirects, &step.unresolved, &segment)
            {
                // The session checkout stays reachable after an unknown cd.
                if level.is_active() && super::edit_guard::checkout_root_of(cwd).is_some() {
                    violations.push(hook_integrity_violation(
                        level,
                        format!("cannot verify shell word `{word}` in a filesystem writer"),
                    ));
                    // Still check other operands for fixed authority violations,
                    // even when this policy level only warns about uncertainty.
                }
            }
            if let Some(mut violation) =
                integrity_write_in_dirs(&tokens, &redirects, level, cwd, &dirs, &step.text, run)
            {
                let authority = violation
                    .message
                    .contains(super::edit_guard::AUTHORITY_PATH)
                    || violation
                        .message
                        .contains(super::edit_guard::GIT_CONFIG_AUTHORITY);
                if authority {
                    violation.level = PolicyLevel::Block;
                    violation.level_fixed = true;
                }
                if authority || level.is_active() {
                    violations.push(violation);
                }
            }
        }
    }
    violations
}

fn prospective_alias_unknown(tokens: &[String]) -> bool {
    let Some((program, args)) = strip_launchers(tokens) else {
        return false;
    };
    let Some((sub, _)) = git_subcommand(args) else {
        return false;
    };
    if basename(program) != "git" || GIT_BUILTINS.contains(&sub) {
        return false;
    }
    let setting = format!("alias.{sub}=");
    args.iter()
        .filter_map(|arg| arg.strip_prefix("-c").unwrap_or(arg).strip_prefix(&setting))
        .next_back()
        .is_some_and(|value| {
            split_alias(value)
                .and_then(|words| words.first().cloned())
                .is_none_or(|first| first == "worktree" || !GIT_BUILTINS.contains(&first.as_str()))
        })
        || configuration_environment_trigger(tokens).is_some()
}

#[allow(clippy::too_many_lines)] // The ordered shell tracker and dispatch share one state transition.
fn evaluate_report_with_runners(
    command: &str,
    ctx: &GuardContext<'_>,
    cwd: &Path,
    read_runners: bool,
) -> Evaluation {
    // A Git line naming a share, verbatim or device path refuses before any
    // repository or configuration lookup (TSK-1002 Codex review 10).
    if let Some(finding) = crate::security::git_preflight::namespace_violation(command) {
        return Evaluation {
            violations: vec![finding],
            notes: Vec::new(),
        };
    }
    let _facts = super::edit_guard::RepoFactsScope::enter();
    // `~` and `$HOME` name the home the line assigns before them (TSK-379).
    let home = line_home::read(command);
    let _home = line_home::Scope::enter(command, &home);
    let mut report = Evaluation::default();
    // A program Git runs from an environment variable is judged as a
    // command of its own in each directory Git may run it in, or refuses
    // when its value or that directory cannot be established (TSK-1002
    // Fable reviews 13 and 14, Codex reviews 12 and 13).
    match crate::security::git_preflight::program_runs(command, cwd) {
        Ok(runs) => {
            for (program, directory) in runs {
                let nested = evaluate_report_with_runners(&program, ctx, &directory, read_runners);
                report.violations.extend(nested.violations);
            }
        }
        Err(why) => report.violations.push(Violation::new(
            "git.hook_integrity",
            ctx.policy.hook_integrity,
            format!("cannot verify the program Git runs: {why}"),
            crate::remedy::HOOK_INTEGRITY.remedy(),
        )),
    }
    let violations = &mut report.violations;
    violations.extend(line_home::unread_violation(
        &home,
        ctx.policy.hook_integrity,
    ));
    // Chained checkout/switch dodges change the branch later segments run on.
    let mut branches = BranchTracker::new(ctx.current_branch);
    branches.line = command.to_string();
    // Disabling hook integrity must not drop the independent branch checks
    // that already read inline Git payloads through the generic expander.
    let expanded = if ctx.policy.hook_integrity.is_active() {
        expand_shell_commands(command)
    } else {
        expand_commands_read(command)
    };
    let segments = &expanded.segments;
    // Where each segment sits (TSK-112): on a flat line, `Some(join)` for a
    // top-level command and `None` for one nested in a substitution or a
    // `bash -c` string; `None` for the whole line when it is not flat.
    let roles = flat_top_level(command).and_then(|top| map_top_level(segments, &top));
    let mut shell = ShellState::new(roles.is_some());
    let line = LineFacts::read(segments, roles.as_deref(), command);
    let run = run_dirs(segments, cwd);
    let expanded_operands = command.contains(['$', '`', '~'])
        || (command.contains("<(") || command.contains("=("))
        || command.contains("<<")
        || segments.iter().any(|segment| {
            let words = command_argv(segment);
            strip_launchers(&words).is_some_and(|(program, args)| {
                matches!(
                    crate::security::unresolved::writer_name(program),
                    "cd" | "chdir"
                        | "pushd"
                        | "popd"
                        | "eval"
                        | "ln"
                        | "cp"
                        | "link"
                        | "pax"
                        | "cpio"
                        | "rsync"
                        | "alias"
                ) || basename(program) == "git"
                    || is_shell(basename(program))
                    || (matches!(basename(program), "source" | ".") && !args.is_empty())
                    || (script_reader(&words).is_some()
                        && (shell_c_argument(args).is_some()
                            || args.iter().any(|a| a == "-s")
                            || command.contains(['<', '|'])))
            })
        });
    if expanded_operands {
        violations.extend(expanded_integrity(
            command,
            cwd,
            ctx.policy.hook_integrity,
            &run,
        ));
    }
    let mut notes = Vec::new();

    // `expand_commands` unwraps the shell constructs an agent can hide a git
    // token behind — subshells `( )`, brace groups `{ }`, `bash -c '…'`,
    // `$(…)`/backticks, newlines, and backgrounding `&` — so a git/gh
    // invocation is evaluated wherever it sits, not only as a segment's first
    // word (the review's wrapper evasions).
    let mut earlier_mutation = command.contains("GIT_INDEX_FILE");
    // The refusals of a reading of a program word the guard cannot fill in
    // carry their way through (TSK-1456): from `.0` on, the hint `.1`.
    let mut reading: (usize, String) = (violations.len(), String::new());
    let hint = |violations: &mut Vec<Violation>, (from, hint): &(usize, String)| {
        for violation in &mut violations[*from..] {
            violation.message.push_str(hint);
        }
    };
    for (idx, segment) in segments.iter().enumerate() {
        hint(violations, &reading);
        reading = (
            violations.len(),
            unread_program_hint(&unread_words(&expanded.readings, idx)),
        );
        branches.discard_state_changed = earlier_mutation;
        earlier_mutation |= may_change_discard_state(segment);
        let top_level = match roles.as_ref().map(|r| r[idx]) {
            Some(Some(join)) => {
                shell.begin(join);
                branches.begin(join);
                true
            }
            _ => false,
        };
        let mut tokens = shell_tokens(segment);
        strip_reserved_words(&mut tokens);
        if tokens.is_empty() {
            continue;
        }

        // Text nested deeper than the reader follows may hide any command.
        if segment == NESTING_UNREAD || segment == "__unresolved_shell_code" {
            if ctx.policy.hook_integrity.is_active() {
                violations.push(hook_integrity_violation(
                    ctx.policy.hook_integrity,
                    format!(
                        "the command nests groups or substitutions more than {NESTING_LIMIT} levels deep, past what the guard reads"
                    ),
                ));
            }
            continue;
        }
        // A program word the guard cannot read (a file substitution, whose
        // file the shell runs) could be git itself.
        if segment == PROGRAM_UNREAD {
            violations.extend(unclassifiable_violation(
                ctx.policy,
                None,
                "a word in the program position that the guard cannot read decides which program runs",
                &crate::remedy::GUARD_UNCLASSIFIABLE,
            ));
            continue;
        }

        // Hook/policy integrity: writes or removes that would disarm or tamper
        // with the enforcement plane, evaluated on ANY command (not just git).
        let moved = line.moves_for(&shell, top_level, &tokens);
        // Literal syntax retains the conservative shell-grammar reading,
        // including zsh grouped globs and unmodeled directory changes. A raw
        // expansion or heredoc would instead rejudge resolved values or data.
        let integrity = if expanded_operands
            && (unresolved_word(segment)
                || segment.contains("<<")
                || script_reader(&command_argv(segment)).is_some())
        {
            None
        } else {
            integrity_write_in_dirs(
                &tokens,
                &redirect_writes(segment),
                ctx.policy.hook_integrity,
                cwd,
                &moved.cwd,
                command,
                &run,
            )
        };
        if let Some(mut v) = integrity {
            let authority = v.message.contains(super::edit_guard::AUTHORITY_PATH)
                || v.message.contains(super::edit_guard::GIT_CONFIG_AUTHORITY);
            if authority {
                v.level = PolicyLevel::Block;
                v.level_fixed = true;
            }
            if authority || ctx.policy.hook_integrity.is_active() {
                // A path writer's finding stands beside the git rules that
                // follow, so at warn it cannot hide their blocks (TSK-1390).
                let beside = path_writers::is_finding(&v);
                violations.push(v);
                if !beside {
                    continue;
                }
            }
        }

        // Anti-laundering: setting an override token in-session is bypass, not
        // override — block it before evaluating whatever it prefixed.
        if let Some(var) = laundered_override(&tokens) {
            violations.push(laundering_violation(var));
            continue;
        }

        // Hook-skip env prefixes (`GIT_SKIP_HOOKS=`, `HUSKY=0`, …) disarm the
        // client hooks; block regardless of the branch (charter §6.1, ADR-0009).
        if ctx.policy.hook_integrity.is_active() {
            if let Some(var) = hook_skip_env(&tokens) {
                violations.push(hook_integrity_violation(
                    ctx.policy.hook_integrity,
                    format!("command sets the hook-skip env var `{var}`"),
                ));
                continue;
            }
        }

        // A `cd <dir>` (as its own simple command) retargets later git ops.
        if let Some(dir) = cd_target(&tokens) {
            if top_level {
                if tokens[0] == "cd" || plain_pushd(segment) {
                    shell.cd(&dir);
                } else {
                    shell.observe(&tokens[0], &tokens[1..]);
                }
            }
            continue;
        }

        // GIT_CONFIG_* env injection of a protected config key (parallel to the
        // hook-skip env vars) — `GIT_CONFIG_KEY_0=core.hooksPath …`.
        if ctx.policy.hook_integrity.is_active() && git_config_env_sets_hooks_path(&tokens) {
            violations.push(hook_integrity_violation(
                ctx.policy.hook_integrity,
                "command injects core.hooksPath via GIT_CONFIG_* env".to_string(),
            ));
            continue;
        }

        // Dispatch on the argument vector the program receives: unquoted
        // redirections are the shell's, not arguments.
        let (mut words, mut marks) = command_argv_marked(segment);
        let written = words.len();
        strip_reserved_words(&mut words);
        marks.drain(..written - words.len());
        let launched = configuration_launch(&words, Some(&marks));
        if top_level {
            // A redirection can fail, and the assignment with it.
            let redirected = words.len() != tokens.len();
            shell.assign(&tokens, launched.map(|(program, _)| program), redirected);
        }
        let Some((program, args)) = launched else {
            continue;
        };
        if top_level {
            shell.observe(program, args);
        }
        match program_kind(program) {
            ProgramKind::Git => {
                let moved = line.moves_for(&shell, top_level, &tokens);
                check_git(
                    args,
                    &mut branches,
                    &moved,
                    ctx,
                    violations,
                    &mut notes,
                    0,
                    cwd,
                );
            }
            ProgramKind::Gh => check_gh(args, ctx, violations),
            // A program named by a substitution could be git itself.
            ProgramKind::Other if has_substitution(program) => {
                violations.extend(unclassifiable_violation(
                    ctx.policy,
                    None,
                    "a command substitution in the program name decides which program runs",
                    &crate::remedy::GUARD_UNCLASSIFIABLE,
                ));
            }
            // A program word the guard cannot fill in (TSK-1456 AC-9).
            ProgramKind::Other
                if marks
                    .get(words.len() - args.len() - 1)
                    .is_some_and(|marked| expands_marked(marked) || unread_pattern(marked)) =>
            {
                let moved = line.moves_for(&shell, top_level, &tokens);
                let from = violations.len();
                check_unread_git_alias(
                    args,
                    &mut branches,
                    &moved,
                    ctx,
                    violations,
                    &mut notes,
                    cwd,
                );
                hint(
                    violations,
                    &(from, unread_program_hint(&[program.to_string()])),
                );
            }
            ProgramKind::Other => {}
        }
    }
    hint(violations, &reading);
    // The closed rule (TSK-242): a line that names a user or system git
    // configuration write and carries a form the guard cannot read refuses,
    // unless a form it does read already refused that write.
    if ctx.policy.hook_integrity.is_active()
        && !violations.iter().any(|v| v.rule == "git.hook_integrity")
    {
        if let Some(target) = crate::security::unresolved::gitconfig_target(command) {
            let names = |word: &str| crate::security::unresolved::gitconfig_target(word).is_some();
            if let Some(form) = crate::security::unresolved::unresolved_form(&expanded, &names) {
                violations.push(hook_integrity_violation(
                    ctx.policy.hook_integrity,
                    format!(
                        "the line names {target}, and {form}, so it could set a git key that runs a program where every repository reads it. Run the git config write as its own visible command, or ask the operator to set it"
                    ),
                ));
            }
        }
    }
    if read_runners {
        match runners::read(command, cwd) {
            Ok(bodies) => {
                for body in bodies {
                    let Some(directory) = body.directory.to_str() else {
                        violations.push(Violation::always_blocking(
                            "git.policy_authority",
                            "cannot represent the Git runner directory without losing path bytes"
                                .to_string(),
                            "use a checkout path the command reader can represent exactly",
                        ));
                        continue;
                    };
                    let nested = format!(
                        "cd {} && {}",
                        quote_words(&[directory.to_string()]),
                        body.command
                    );
                    let judged = evaluate_report_with_runners(&nested, ctx, cwd, false);
                    violations.extend(judged.violations);
                    notes.extend(judged.notes);
                }
            }
            Err(why)
                if ctx.policy.hook_integrity.is_active()
                    && !violations.iter().any(|finding| {
                        finding.level == PolicyLevel::Block
                            && matches!(
                                finding.rule.as_str(),
                                "git.policy_authority" | "git.hook_integrity"
                            )
                    }) =>
            {
                violations.push(runners::unread(&why));
            }
            Err(_) => {}
        }
    }

    report.notes = notes;
    report
}

/// The argument vector of every simple command in `command`, read the way
/// git-guard reads them (TSK-136): subshells, groups, control-structure
/// bodies, `$(…)`, backticks, `bash -c`/`eval` strings and script heredoc
/// bodies unwrapped; quotes and escapes removed; redirections, leading
/// reserved words (`!`, `time`, `do`, …), assignments and the `env`,
/// `command`, `builtin` and `exec` launchers stripped. The first element is
/// the program as written, which may still hold a substitution. Each comes
/// with the same words as written ([`ShellWord::marked`]) and the program
/// words the guard could not fill in that it is a reading of
/// ([`unread_words`], TSK-1456).
pub(crate) fn simple_commands(command: &str) -> Vec<SimpleCommand> {
    let expanded = expand_commands_read(command);
    expanded
        .segments
        .iter()
        .enumerate()
        .filter_map(|(index, segment)| {
            let (mut words, mut marks) = command_argv_marked(segment);
            let written = words.len();
            strip_reserved_words(&mut words);
            marks.drain(..written - words.len());
            let (at, _) = launched_at_written(&words, Some(&marks))?;
            Some(SimpleCommand {
                words: words.split_off(at),
                marks: marks.split_off(at),
                unread: unread_words(&expanded.readings, index),
            })
        })
        .collect()
}

/// One simple command [`simple_commands`] reads.
pub(crate) struct SimpleCommand {
    /// The program and its arguments, quotes removed.
    pub(crate) words: Vec<String>,
    /// The same words as written ([`ShellWord::marked`]).
    pub(crate) marks: Vec<String>,
    /// The program words the guard could not fill in that this command is
    /// a reading of.
    pub(crate) unread: Vec<String>,
}

/// Shell reserved words that can open a segment of a control structure
/// (`do git commit`, `then git push`) or prefix a command (`! git commit`,
/// `time git commit`). The command after them runs all the same.
const LEADING_RESERVED_WORDS: &[&str] = &[
    "if", "then", "else", "elif", "do", "while", "until", "!", "time",
];

/// Drop the reserved words that open a segment, and `time`'s own options, so
/// the command they introduce is judged (TSK-112).
pub(crate) fn strip_reserved_words(words: &mut Vec<String>) {
    let mut at = 0;
    while let Some(word) = words.get(at) {
        let after_time = at > 0 && words[at - 1] == "time" && word.starts_with('-');
        if LEADING_RESERVED_WORDS.contains(&word.as_str()) || after_time {
            at += 1;
        } else {
            break;
        }
    }
    words.drain(..at);
}

/// Which program a segment invokes, for dispatch. The basename is taken so a
/// path form (`/usr/bin/git`) is still recognized.
enum ProgramKind {
    Git,
    Gh,
    Other,
}

fn program_kind(program: &str) -> ProgramKind {
    match basename(program) {
        "git" => ProgramKind::Git,
        "gh" => ProgramKind::Gh,
        _ => ProgramKind::Other,
    }
}

/// The final path component of a token (`/usr/bin/git` -> `git`).
pub(crate) fn basename(token: &str) -> &str {
    token.rsplit('/').next().unwrap_or(token)
}

/// The override env vars a human may set in their own terminal but an agent
/// must never set in-session (ADR-0007): the human override and the integrate
/// gate token.
const OVERRIDE_ENV_VARS: &[&str] = &[HUMAN_OVERRIDE_ENV, INTEGRATE_TOKEN_ENV];

/// Detect an in-session attempt to set an override token. Covers the env-prefix
/// assignment (`VAR=1 git …`); `export VAR[=…]`; the `env` family including a
/// path form (`env`, `/usr/bin/env`) and a `command`/`builtin` prefix
/// (`command env VAR=…`); the shell declaration builtins (`declare -x`,
/// `typeset`, `readonly`, `local`); and an override carried inside a
/// `git config alias.*` value (`git config alias.x '!VAR=1 git …'`). These are
/// floor-raises, not a solve — an env var is not authentication (ADR-0009);
/// a determined agent has other ways to set its own environment.
fn laundered_override(tokens: &[String]) -> Option<&'static str> {
    let assigns = |t: &str| {
        OVERRIDE_ENV_VARS
            .iter()
            .copied()
            .find(|v| is_assignment_of(t, v))
    };
    let names = |t: &str| OVERRIDE_ENV_VARS.iter().copied().find(|v| **v == *t);

    // An override var carried inside any token (e.g. a `git config alias.*`
    // value `!CODEFLOW_HUMAN_OVERRIDE=1 git …`) — the assignment is embedded,
    // not a leading prefix, so the positional scan below would miss it. The
    // program is judged after its launchers (`command git config …`,
    // `env X=1 git config …`), so printed text naming git is not.
    let git_config = strip_launchers(tokens).is_some_and(|(program, args)| {
        basename(program) == "git" && args.iter().any(|t| t == "config")
    });
    if git_config {
        if let Some(var) = tokens.iter().find_map(|t| embedded_override_assignment(t)) {
            return Some(var);
        }
    }

    // Leading env-prefix assignments and the env/declare/command builtins.
    let mut idx = 0;
    while idx < tokens.len() {
        let t = tokens[idx].as_str();
        if let Some(var) = assigns(t) {
            return Some(var); // VAR=... as an env-prefix
        }
        if leading_word(t, Taker::Shell) == LeadingWord::Assignment {
            idx += 1; // some other harmless assignment prefix — keep scanning
            continue;
        }
        // `command`/`builtin`/`exec` just prefix another simple command —
        // skip them and their options and re-examine the word they wrap
        // (`command env VAR=…`, `command -p env VAR=…`).
        if is_prefix_launcher(t) {
            match skip_launcher_options(t, tokens, idx + 1) {
                Some(next) => {
                    idx = next;
                    continue;
                }
                None => break,
            }
        }
        // `env` (any path form), `export`, and the declaration builtins all
        // carry the assignment in their arguments.
        let word = basename(t);
        if word == "env" || t == "export" || is_declare_builtin(t) {
            for arg in &tokens[idx + 1..] {
                if let Some(var) = assigns(arg) {
                    return Some(var);
                }
                // `export VAR` (no value) still primes a later assignment.
                if (t == "export" || is_declare_builtin(t)) && names(arg).is_some() {
                    return names(arg);
                }
            }
        }
        break;
    }
    None
}

/// `true` for the shell declaration builtins that can set/export a variable.
fn is_declare_builtin(t: &str) -> bool {
    matches!(t, "declare" | "typeset" | "readonly" | "local")
}

/// If `token` contains `<OVERRIDE_VAR>=` anywhere (not only as a leading
/// prefix), return that variable — for override tokens smuggled inside a quoted
/// value such as a git alias body.
fn embedded_override_assignment(token: &str) -> Option<&'static str> {
    OVERRIDE_ENV_VARS
        .iter()
        .copied()
        .find(|v| token.contains(&format!("{v}=")))
}

/// `true` when `token` is `VAR=<anything>` for exactly `var`.
fn is_assignment_of(token: &str, var: &str) -> bool {
    token.split_once('=').is_some_and(|(name, _)| name == var)
}

fn laundering_violation(var: &str) -> Violation {
    Violation::always_blocking(
        "git.override_token_laundering",
        format!("command sets the override token `{var}` in-session"),
        "override tokens are human-only; setting them in-session is bypass — a human runs the sanctioned path (PR merge / `codeflow integrate` / `CODEFLOW_HUMAN_OVERRIDE`) from their own terminal",
    )
}

fn hook_integrity_violation(level: PolicyLevel, message: String) -> Violation {
    Violation::new(
        "git.hook_integrity",
        level,
        message,
        crate::remedy::HOOK_INTEGRITY.remedy(),
    )
}

// ---------------------------------------------------------------------------
// hook / policy integrity (task: HOOK-PLANE SELF-DISARM)
// ---------------------------------------------------------------------------

/// `true` when `s` names the `core.hooksPath` config key. Git config
/// section+name are case-insensitive (`core.hookspath` sets the same key), so
/// the comparison is too — matching a spelling, not a case.
fn mentions_hooks_path(s: &str) -> bool {
    s.to_ascii_lowercase().contains("core.hookspath")
}

/// Collect the leading `VAR=val` assignments of a simple command — the env
/// prefixes plus those carried by `env`/`export`/`declare`-family/`command`.
fn leading_env_assignments(tokens: &[String]) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < tokens.len() {
        let t = tokens[idx].as_str();
        if let Some((n, v)) = t.split_once('=') {
            if leading_word(t, Taker::Shell) == LeadingWord::Assignment {
                out.push((n, v));
                idx += 1;
                continue;
            }
        }
        break;
    }
    if let Some(t) = tokens.get(idx) {
        let word = basename(t);
        if word == "env" || t == "export" || is_declare_builtin(t) || t == "command" {
            for a in &tokens[idx + 1..] {
                if let Some((n, v)) = a.split_once('=') {
                    if leading_word(a, Taker::Env) == LeadingWord::Assignment {
                        out.push((n, v));
                    }
                }
            }
        }
    }
    out
}

/// Detect a `core.hooksPath` set through git's `GIT_CONFIG_*` env mechanism —
/// `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=…` or
/// the older `GIT_CONFIG_PARAMETERS='core.hooksPath=…'`. Parallel to the
/// hook-skip env vars: an env-set of a protected key disarms the plane.
fn git_config_env_sets_hooks_path(tokens: &[String]) -> bool {
    leading_env_assignments(tokens)
        .into_iter()
        .any(|(name, val)| {
            (name.starts_with("GIT_CONFIG_KEY_") || name == "GIT_CONFIG_PARAMETERS")
                && mentions_hooks_path(val)
        })
}

/// Inspect assignments before launchers are stripped, including prior exports.
pub(super) fn transport_config_environment(command: &str) -> bool {
    configuration_environment_change(command).is_some()
}

fn configuration_variable(name: &str) -> bool {
    name.starts_with("GIT_CONFIG") || matches!(name, "HOME" | "XDG_CONFIG_HOME")
}

/// Whether a variable a judged command assigns is one of Git's own
/// (`GIT_*`): the alias precheck (TSK-1456) and the agent-push destination
/// check (TSK-1479) both step aside when the line sets one.
fn git_variable(name: &str) -> bool {
    name.starts_with("GIT_")
}

fn configuration_environment_change(command: &str) -> Option<String> {
    expand_commands(command).iter().find_map(|segment| {
        let mut tokens = command_argv(segment);
        strip_reserved_words(&mut tokens);
        configuration_environment_trigger(&tokens).or_else(|| configuration_shell_change(segment))
    })
}

/// The closing rule covers Git's configuration, location and program inputs.
fn configuration_input(name: &str) -> bool {
    configuration_variable(name)
        || GIT_LOCATION_VARS.contains(&name)
        || matches!(
            name,
            "GIT_EXEC_PATH"
                | "GIT_TEMPLATE_DIR"
                | "GIT_INDEX_FILE"
                | "GIT_CEILING_DIRECTORIES"
                | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
                | "GIT_NAMESPACE"
                | "GIT_OBJECT_DIRECTORY"
                | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
                | "GIT_EDITOR"
                | "GIT_SEQUENCE_EDITOR"
                | "GIT_PAGER"
                | "GIT_SSH"
                | "GIT_SSH_COMMAND"
                | "GIT_EXTERNAL_DIFF"
                | "GIT_ASKPASS"
                | "GIT_PROXY_COMMAND"
        )
}

/// A line-wide backstop, consumed only by configuration-dependent decisions.
/// Ordinary Git operands are excluded; shell writes and plain reads are read
/// before quote removal so redirections and parameter syntax are not lost.
pub(crate) fn configuration_line_backstop(command: &str) -> Option<String> {
    expand_commands(command).iter().find_map(|segment| {
        if let Some(reason) = configuration_shell_change(segment) {
            return Some(reason);
        }
        let mut words = command_argv(segment);
        strip_reserved_words(&mut words);
        let git = strip_launchers(&words)
            .is_some_and(|(program, _)| matches!(program_kind(program), ProgramKind::Git));
        configuration_text_backstop(segment, !git).or_else(|| {
            if git {
                return None;
            }
            words
                .iter()
                .take_while(|word| word.contains('='))
                .find_map(|word| configuration_destination("assignment", word))
        })
    })
}

fn configuration_text_backstop(text: &str, inspect_names: bool) -> Option<String> {
    let bytes = text.as_bytes();
    let identifier = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut reads = BTreeSet::new();
    let (mut single, mut double) = (false, false);
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if !single => {
                at += 2;
                continue;
            }
            b'\'' if !double => single = !single,
            b'"' if !single => double = !double,
            b'$' if !single => {
                let braced = bytes.get(at + 1) == Some(&b'{');
                let start = at + if braced { 2 } else { 1 };
                let end = start
                    + bytes
                        .get(start..)
                        .unwrap_or_default()
                        .iter()
                        .take_while(|byte| identifier(**byte))
                        .count();
                if end > start && (!braced || bytes.get(end) == Some(&b'}')) {
                    reads.insert((start, end));
                }
            }
            b'{' if !single && !double => {
                if let Some(close) = text[at + 1..].find('}').map(|end| at + 1 + end) {
                    if matches!(bytes.get(close + 1), Some(b'>' | b'<')) {
                        return Some(format!(
                            "unresolved configuration write in variable redirection {{{}}}",
                            &text[at + 1..close]
                        ));
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    if !inspect_names {
        return None;
    }
    at = 0;
    while at < bytes.len() {
        if !identifier(bytes[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && identifier(bytes[at]) {
            at += 1;
        }
        let name = &text[start..at];
        if configuration_input(name) && !reads.contains(&(start, at)) {
            return Some(format!(
                "configuration variable {name} outside a plain read in a non-Git segment"
            ));
        }
    }
    None
}

/// Resolve a literal path or a plain inherited HOME read without shell code.
pub(crate) fn inherited_path(word: &str) -> Option<String> {
    expand_word(word, &HashMap::new()).ok()
}

fn configuration_variable_reason(word: &str) -> Option<String> {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    let name = name.trim_end_matches('+');
    let name = name.split_once('[').map_or(name, |(name, _)| name);
    configuration_variable(name).then(|| format!("environment variable {name}"))
}

/// A literal non-configuration destination stays safe even with a dynamic value.
/// An unresolved destination could name any configuration variable.
fn configuration_destination(program: &str, word: &str) -> Option<String> {
    let name = word
        .split_once('=')
        .map_or(word, |(name, _)| name.strip_suffix('+').unwrap_or(name));
    if program == "assignment"
        && name.contains('/')
        && !unresolved_word(name)
        && !name.contains(['{', '}', '?', '*', '[', ']', '(', ')'])
    {
        // A slash in the literal prefix makes this a path, not a variable.
        return None;
    }
    if let Some(reason) = configuration_variable_reason(word) {
        return Some(reason);
    }
    // Quote removal may leave a brace word with several possible names.
    // Preserve a named trigger when one reading is a configuration input;
    // otherwise every non-name shape (including an unreadable brace word)
    // is unresolved, rather than another spelling to enumerate.
    let readings = word_readings(name);
    if let Some(reason) = readings.as_ref().and_then(|words| {
        words
            .iter()
            .find_map(|word| configuration_variable_reason(word))
    }) {
        return Some(reason);
    }
    (!assignment_name(name) || readings.is_none())
        .then(|| format!("unresolved variable destination in {program}: {name}"))
}

/// The words after every leading word some shell or launcher may take as an
/// assignment ([`leading_word`] is not [`LeadingWord::Program`]), and after
/// any other word holding `=` that cannot be a Git or launcher program: the
/// second reading the outward reader inspects for a possible Git
/// invocation, beside the first, which judges such a word as the program.
/// The shape check separately refuses an unresolved destination at that
/// decision; an uncertain prefix must not hide the command being judged.
pub(crate) fn configuration_assignment_tail(words: &[String]) -> &[String] {
    let count = words
        .iter()
        .take_while(|word| {
            word.contains('=')
                && (leading_word(word, Taker::Shell) != LeadingWord::Program
                    || !configuration_program(word))
        })
        .count();
    &words[count..]
}

fn configuration_program(word: &str) -> bool {
    !matches!(program_kind(word), ProgramKind::Other)
        || is_prefix_launcher(word)
        || launcher_name(word) == "env"
}

/// Whether dispatch looks past `word`, with its writing `marked` when the
/// caller has it ([`leading_word_written`]), to the command after it: an
/// assignment the shell takes, even when its value ends with `/git`, or a
/// word holding `=` that cannot be a Git or launcher program. A word some
/// reader may take as an assignment and that may be Git or a launcher is
/// judged as the program here, and so is one the shell runs because a
/// quote stands in its name or `=` when the shell fills in part of it;
/// [`expand_segments`] judges the command after either as a reading of its
/// own (TSK-1456).
fn looked_past(word: &str, marked: Option<&str>) -> bool {
    let placed = match marked {
        Some(marked) => leading_word_written(marked, Taker::Shell),
        None => leading_word(word, Taker::Shell),
    };
    let quoted = placed != LeadingWord::Assignment
        && leading_word(word, Taker::Shell) == LeadingWord::Assignment;
    word.contains('=')
        && (placed == LeadingWord::Assignment
            || !(configuration_program(word) || (quoted && expands(word))))
}

/// The program a segment's words run and its arguments, for dispatch, with
/// the words as written ([`command_argv_marked`]) when the caller has them,
/// parallel to `words`.
fn configuration_launch<'w>(
    words: &'w [String],
    marks: Option<&[String]>,
) -> Option<(&'w str, &'w [String])> {
    let marks = marks.filter(|marks| marks.len() == words.len());
    let past = |at: usize| looked_past(&words[at], marks.map(|marks| marks[at].as_str()));
    let mut from = 0;
    loop {
        let mut tail = from;
        while tail < words.len() && past(tail) {
            tail += 1;
        }
        let (at, _) = launched_at_written(&words[tail..], marks.map(|marks| &marks[tail..]))?;
        let at = tail + at;
        if !past(at) {
            return Some((words[at].as_str(), &words[at + 1..]));
        }
        // An env/launcher may expose another unresolved assignment prefix.
        from = at + 1;
    }
}

/// Variable-writing builtins have destination operands, unlike ordinary data.
fn configuration_builtin_trigger(program: &str, args: &[String]) -> Option<String> {
    if matches!(program, "export" | "unset") || is_declare_builtin(program) {
        if is_declare_builtin(program)
            && args
                .iter()
                .take_while(|arg| arg.as_str() != "--")
                .any(|arg| {
                    arg.strip_prefix('-')
                        .is_some_and(|flags| flags.contains('n'))
                })
        {
            return Some(format!("unsupported nameref option {program} -n"));
        }
        return args
            .iter()
            .filter(|word| !word.starts_with('-'))
            .find_map(|word| configuration_destination(program, word));
    }
    match program {
        "read" | "getln" | "mapfile" | "readarray" => {
            let mut at = 0;
            while let Some(option) = args.get(at).filter(|word| word.starts_with('-')) {
                at += 1;
                if option == "--" {
                    break;
                }
                // Skip option values, but inspect read -a's array destination.
                let options_with_values = if program == "read" {
                    "adinNptu"
                } else {
                    "dnuOsCc"
                };
                for (index, flag) in option.char_indices().skip(1) {
                    if options_with_values.contains(flag) {
                        let attached = &option[index + flag.len_utf8()..];
                        let value = if attached.is_empty() {
                            let value = args.get(at).map(String::as_str);
                            at += 1;
                            value
                        } else {
                            Some(attached)
                        };
                        if program == "read" && flag == 'a' {
                            if let Some(reason) =
                                value.and_then(|word| configuration_destination(program, word))
                            {
                                return Some(reason);
                            }
                        }
                        break;
                    }
                }
            }
            args.get(at..)?
                .iter()
                .find_map(|word| configuration_destination(program, word))
        }
        "printf" | "print" => {
            let options = args.iter().take_while(|arg| arg.starts_with('-'));
            for (index, option) in options.enumerate() {
                if option == "--" {
                    break;
                }
                if let Some(flags) = option.strip_prefix('-') {
                    if let Some(position) = flags.find('v') {
                        let attached = &flags[position + 1..];
                        let destination = if attached.is_empty() {
                            args.get(index + 1).map(String::as_str)
                        } else {
                            Some(attached)
                        };
                        return destination
                            .and_then(|word| configuration_destination(program, word));
                    }
                }
            }
            None
        }
        "getopts" => args
            .get(1)
            .and_then(|word| configuration_destination(program, word)),
        "let" => args.iter().find_map(|word| {
            if unresolved_word(word) {
                Some("unresolved variable destination in let".into())
            } else {
                // Arithmetic expressions may contain several assignments.
                configuration_destination(program, word).or_else(|| {
                    word.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                        .find_map(configuration_variable_reason)
                })
            }
        }),
        "for" if args.get(1).is_some_and(|word| word == "in") => args
            .first()
            .and_then(|word| configuration_destination(program, word)),
        _ => None,
    }
}

/// A builtin or an assignment expansion can change later commands' environment.
pub(crate) fn configuration_shell_change(segment: &str) -> Option<String> {
    for word in shell_words(segment) {
        if let Some((name, value)) = word.text.split_once('=') {
            if value.starts_with('(') && word.unquoted_prefix > name.len() + 1 {
                return Some(format!("unsupported array assignment to {name}"));
            }
        }
    }
    let mut words = command_argv(segment);
    strip_reserved_words(&mut words);
    if let Some(reason) = words
        .iter()
        .take_while(|word| word.contains('='))
        .find_map(|word| configuration_destination("assignment", word))
    {
        return Some(reason);
    }
    if let Some(reason) = strip_launchers(&words)
        .and_then(|(program, args)| configuration_builtin_trigger(program, args))
    {
        return Some(reason);
    }
    // Read expansion syntax before quote removal. Single-quoted or escaped
    // examples are data; ${NAME:=value} or ${NAME=value} writes NAME here.
    let mut single = false;
    let mut double = false;
    let mut chars = segment.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if !single => {
                chars.next();
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '$' if !single => {
                if let Some(expression) = arithmetic_expansion(chars.as_str()) {
                    if let Some(name) = expression
                        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                        .find(|name| configuration_input(name))
                    {
                        return Some(format!(
                            "environment variable {name} in arithmetic expansion"
                        ));
                    }
                }
                let Some(rest) = chars.as_str().strip_prefix('{') else {
                    continue;
                };
                let body = rest.split('}').next().unwrap_or(rest);
                if let Some((head, _)) = body.split_once('=') {
                    let head = head.trim_end_matches(':');
                    if !assignment_name(head) {
                        return Some(format!(
                            "unresolved variable destination in parameter expansion: {head}"
                        ));
                    }
                }
                let len = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(rest.len());
                let (name, operator) = rest.split_at(len);
                if operator.starts_with(":=")
                    || operator.starts_with("::=")
                    || operator.starts_with('=')
                {
                    if let Some(reason) = configuration_variable_reason(name) {
                        return Some(reason);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Retain either shell arithmetic spelling, including nested array subscripts.
/// An unterminated expression keeps its remaining text for fail-closed inspection.
fn arithmetic_expansion(after_dollar: &str) -> Option<&str> {
    let (open, close, mut depth) = if after_dollar.starts_with('[') {
        ('[', ']', 1usize)
    } else if after_dollar.starts_with("((") {
        ('(', ')', 2usize)
    } else {
        return None;
    };
    let body = &after_dollar[depth..];
    for (at, ch) in body.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(&body[..at]);
            }
        }
    }
    Some(body)
}

/// Inspect only assignments and launcher/builtin operands, never Git data.
pub(crate) fn configuration_environment_trigger(tokens: &[String]) -> Option<String> {
    let variable = configuration_variable_reason;
    let mut at = 0;
    loop {
        while let Some(word) = tokens.get(at).filter(|word| word.contains('=')) {
            if let Some(reason) = configuration_destination("assignment", word) {
                return Some(reason);
            }
            at += 1;
        }
        let program = tokens.get(at)?;
        let name = launcher_name(program);
        if name == "env" {
            let end = env_options(tokens, at + 1, &mut Vec::new()).ok()?;
            let mut index = at + 1;
            while index < end {
                let word = &tokens[index];
                if matches!(word.as_str(), "-i" | "-" | "--ignore-environment") {
                    return Some(format!("unsupported environment option env {word}"));
                }
                if matches!(word.as_str(), "-u" | "--unset") {
                    if let Some(reason) = tokens.get(index + 1).and_then(|word| variable(word)) {
                        return Some(reason);
                    }
                    index += 2;
                } else if matches!(word.as_str(), "-C" | "--chdir" | "-P" | "-a" | "--argv0") {
                    index += 2;
                } else {
                    if let Some(reason) = word
                        .strip_prefix("--unset=")
                        .or_else(|| word.strip_prefix("-u"))
                        .and_then(variable)
                        .or_else(|| assignment(word).and_then(|_| variable(word)))
                    {
                        return Some(reason);
                    }
                    index += 1;
                }
            }
            at = end;
        } else if is_prefix_launcher(program) {
            at = skip_launcher_options(program, tokens, at + 1)?;
        } else {
            return configuration_builtin_trigger(program, &tokens[at + 1..]);
        }
    }
}

/// Env vars whose in-session assignment disables the client hooks. `HUSKY`
/// only disarms at `=0`; the rest disarm at any value.
const HOOK_SKIP_ENV_VARS: &[&str] = &[
    "GIT_SKIP_HOOKS",
    "SKIP_HOOKS",
    "PRE_COMMIT_ALLOW_NO_CONFIG",
    "GIT_HOOKS_PATH",
];

/// Detect a hook-skip env var set as a leading prefix or via the env/declare
/// builtins (`GIT_SKIP_HOOKS=1 git …`, `HUSKY=0 …`, `env HUSKY=0 …`).
fn hook_skip_env(tokens: &[String]) -> Option<&'static str> {
    let matches_var = |t: &str| -> Option<&'static str> {
        let (name, val) = t.split_once('=')?;
        if name == "HUSKY" && val == "0" {
            return Some("HUSKY");
        }
        HOOK_SKIP_ENV_VARS.iter().copied().find(|v| **v == *name)
    };

    let mut idx = 0;
    while idx < tokens.len() {
        let t = tokens[idx].as_str();
        if let Some(v) = matches_var(t) {
            return Some(v);
        }
        if leading_word(t, Taker::Shell) == LeadingWord::Assignment {
            idx += 1;
            continue;
        }
        if t == "command" || t == "builtin" {
            idx += 1;
            continue;
        }
        let word = basename(t);
        if word == "env" || t == "export" || is_declare_builtin(t) {
            for arg in &tokens[idx + 1..] {
                if let Some(v) = matches_var(arg) {
                    return Some(v);
                }
            }
        }
        break;
    }
    None
}

// Only the directory form has cd semantics; stack indexes and `-n` do not.
fn plain_pushd(segment: &str) -> bool {
    let mut tokens = command_argv(segment);
    strip_reserved_words(&mut tokens);
    let Some((program, args)) = tokens.split_first() else {
        return false;
    };
    let args = if args.first().is_some_and(|arg| arg == "--") {
        &args[1..]
    } else {
        args
    };
    program == "pushd" && matches!(args, [dir] if !dir.starts_with(['+', '-']))
}

/// A `cd <dir>`/`pushd <dir>` simple command that retargets later git ops.
fn cd_target(tokens: &[String]) -> Option<String> {
    let first = tokens.first()?.as_str();
    if first != "cd" && first != "pushd" {
        return None;
    }
    tokens[1..]
        .iter()
        .find(|t| !t.starts_with('-'))
        .cloned()
        .filter(|d| !d.is_empty())
}

/// The hook shims and the integrity files: directory prefixes and exact files
/// whose mutation would disarm or falsify the enforcement plane.
const INTEGRITY_PREFIXES: &[&str] = &[".git/hooks", ".git/refs/remotes", ".codeflow/git-hooks"];
const INTEGRITY_FILES: &[&str] = &[
    ".codeflow/policy.json",
    ".codeflow/project.toml",
    ".git/config",
    ".git/packed-refs",
];

/// Collapse the path spellings that name the same file — `//`, `/./`, a
/// trailing `/`, and a leading `./` — so a matcher compares the real path, not
/// a literal contiguous substring (the review's `.codeflow//policy.json` /
/// `.codeflow/./policy.json` / `.git//hooks` variants). `..` is deliberately
/// left unresolved (traversal is a separate, documented residual).
fn normalize_path(s: &str) -> String {
    let absolute = s.starts_with('/');
    let parts: Vec<&str> = s
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

fn integrity_write_in_dirs(
    tokens: &[String],
    redirects: &Redirects,
    level: PolicyLevel,
    cwd: &Path,
    dirs: &Cwd,
    line: &str,
    run: &RunDirs,
) -> Option<Violation> {
    // These programs cannot write an operand. Their nested substitutions and
    // script bodies are visited separately; only their redirections can write.
    if redirects.targets.is_empty()
        && redirects.unread.is_empty()
        && (read_only_program(tokens)
            || tokens.first().is_some_and(|word| {
                matches!(
                    word.as_str(),
                    "cd" | "chdir" | "pushd" | "popd" | "true" | "false" | "eval" | "source" | "."
                )
            }))
    {
        return None;
    }
    if let Some(v) = dot_glob_option_violation(tokens, redirects, level, line) {
        return Some(v);
    }
    match dirs {
        Cwd::Paths(dirs) => dirs.iter().find_map(|dir| {
            integrity_write_violation(tokens, redirects, level, &cwd.join(dir), cwd, line)
        }),
        Cwd::Unknown(_) => integrity_write_in_run(tokens, redirects, level, run, cwd, line),
    }
}

/// A line that turns on a shell option making patterns match names that
/// start with `.` (Bash `dotglob` or `GLOBIGNORE`, zsh `globdots`), with a
/// command that is not proven to only read and has a pattern among its
/// words or write targets: the guard reads patterns with the default
/// options, so it refuses (TSK-216 round 16).
pub(crate) fn dot_glob_option(line: &str) -> Option<&'static str> {
    let folded: String = line
        .chars()
        .filter(|c| *c != '_')
        .collect::<String>()
        .to_lowercase();
    ["dotglob", "globignore", "globdots"]
        .into_iter()
        .find(|option| folded.contains(option))
}

fn dot_glob_option_violation(
    tokens: &[String],
    redirects: &Redirects,
    level: PolicyLevel,
    line: &str,
) -> Option<Violation> {
    let option = dot_glob_option(line)?;
    if read_only_program(tokens) {
        return None;
    }
    let patterned = tokens.iter().skip(1).any(|t| has_glob(t))
        || words_of(&redirects.targets).iter().any(|t| has_glob(t))
        || redirects.unread.iter().any(|t| has_glob(t));
    patterned.then(|| {
        hook_integrity_violation(
            level,
            format!(
                "the line turns on `{option}`, which lets a pattern match names that start with `.`, and the guard reads patterns with the default options"
            ),
        )
    })
}

/// Programs that can change the paths they are given, directly or through
/// the command they run.
const WRITING_PROGRAMS: &[&str] = &[
    "rm",
    "unlink",
    "rmdir",
    "mv",
    "cp",
    "ln",
    "tee",
    "truncate",
    "shred",
    "chmod",
    "chown",
    "chgrp",
    "chflags",
    "install",
    "dd",
    "rsync",
    "sed",
    "find",
    "xargs",
    "parallel",
    "trash",
    "trash-put",
];

/// A word as the guard shows it in a message: a command substitution the
/// tokenizer cut out reads as `$(...)`.
pub(crate) fn shown_word(word: &str) -> String {
    word.replace([git_target::SUBSTITUTED, SUBSTITUTED_BARE], "$(...)")
}

/// The words a list of arguments holds, each split at blanks and shell
/// operators as the file system reads them, so a `sed` script's `w FILE`
/// yields `FILE`.
fn words_of<'a>(args: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    args.into_iter()
        .flat_map(|arg| {
            let text = canonical_text(arg);
            line_words(&text).map(str::to_string).collect::<Vec<_>>()
        })
        .collect()
}

/// What a command does to paths when the guard cannot tell the directory
/// it runs in (TSK-216 round 6).
enum UnknownDirUse {
    /// It only reads: a `find` whose actions change nothing, an `xargs` or
    /// `parallel` running a read-only program, or a program that writes
    /// no paths it is given.
    Reads,
    /// It can write, and these words could name what it writes.
    Words(Vec<String>),
    /// It can write through text the guard cannot see from here.
    Uncertain(String),
}

/// Classify a command by what it changes before its words are read by
/// name, with the same readings the checks from a known directory use:
/// the `find` action checks, the read-only programs `xargs` and `parallel`
/// run, and the `sed` read clearance.
fn unknown_dir_use(name: &str, args: &[String], line: &str) -> UnknownDirUse {
    let name = crate::security::unresolved::writer_name(name);
    let line_words_all = || {
        let text = canonical_text(line);
        line_words(&text).map(str::to_string).collect::<Vec<_>>()
    };
    match name {
        "find" if !find_mutates(args) => UnknownDirUse::Reads,
        "find" => UnknownDirUse::Words(line_words_all()),
        "xargs" => match xargs_command(args) {
            Some(command) if !read_only_program(command) => UnknownDirUse::Words(line_words_all()),
            _ => UnknownDirUse::Reads,
        },
        "parallel" => match args.iter().position(|arg| !arg.starts_with('-')) {
            Some(start) if read_only_program(&args[start..]) => UnknownDirUse::Reads,
            _ => UnknownDirUse::Words(line_words_all()),
        },
        "sed" => sed_unknown_dir_use(args, line),
        _ if WRITING_PROGRAMS.contains(&name) => UnknownDirUse::Words(words_of(args)),
        _ => UnknownDirUse::Reads,
    }
}

/// A `sed` from an unknown directory: the files it only reads are cleared
/// as from anywhere else; the names its script writes, its in-place files
/// and option values are read by name, a script from its input by the rest
/// of the line, and a relative script file it cannot see is uncertain. The
/// text of a script is data, not a word that could name a path.
fn sed_unknown_dir_use(args: &[String], line: &str) -> UnknownDirUse {
    let reads = sed_read_flags(args);
    // A script is not a path (issue 147): the names it writes stand in for
    // its text.
    let scripts = sed_script_flags(args);
    let mut words = words_of(
        args.iter()
            .zip(reads.iter().zip(&scripts))
            .filter(|(_, (read, script))| !**read && !**script)
            .map(|(a, _)| a),
    );
    if let SedRead::Read(names) = sed_script_names(args, None) {
        words.extend(words_of(names.iter()));
    }
    for spec in SED_GRAMMARS {
        for file in parse_options(args, spec).values_of('f', "--file") {
            if matches!(file, "-" | "/dev/stdin") {
                let elsewhere = line_without_reads(line, "sed", args, &reads);
                words.extend(words_of(std::iter::once(&elsewhere)));
            } else if !Path::new(file).is_absolute() {
                return UnknownDirUse::Uncertain(format!(
                    "its script file `{file}` lies where the guard cannot read it"
                ));
            }
        }
    }
    UnknownDirUse::Words(words)
}

/// Which arguments of a `sed` are files it only reads, by position
/// (TSK-216 round 8): without `-i`, an operand both grammars read as an
/// input file. A redirection and its target (`<<< TEXT`, `< FILE`, a
/// heredoc operator) is never one: it is shell text, judged whole.
fn sed_read_flags(args: &[String]) -> Vec<bool> {
    let in_place = requests_in_place(args);
    let gnu = sed_operands_in(args, &SED_OPTIONS);
    let bsd = sed_operands_in(args, &BSD_SED_OPTIONS);
    let operand_in = |arg: &String, operands: &[&str]| {
        operands
            .iter()
            .any(|op| std::ptr::eq(op.as_ptr(), arg.as_ptr()) && op.len() == arg.len())
    };
    let mut redirected = vec![false; args.len()];
    for (at, arg) in args.iter().enumerate() {
        if let Some(len) = redirect_operator_len(arg) {
            redirected[at] = true;
            if len == arg.len() {
                if let Some(target) = redirected.get_mut(at + 1) {
                    *target = true;
                }
            }
        }
    }
    args.iter()
        .enumerate()
        .map(|(at, arg)| {
            !in_place && !redirected[at] && operand_in(arg, &gnu) && operand_in(arg, &bsd)
        })
        .collect()
}

/// The command line a `sed` script from its input can come from, without
/// the files this `sed` only reads (TSK-216 round 8), or the line an
/// `xargs` or a `find` is judged against, without the search
/// patterns of the command it runs (TSK-380). The line is judged command
/// by command: every other command, producers, heredoc bodies and
/// here-strings included, is kept whole. In the one command that runs
/// `program` with this argument list, the words at the dropped positions
/// are left out; nothing is searched for by text. When no command, or
/// more than one, has that argument list, the position cannot be
/// established and the whole line is kept.
fn line_without_reads(line: &str, program: &str, args: &[String], reads: &[bool]) -> String {
    let expansion = line_expansion(line);
    let segments = &expansion.segments;
    let mut own = Vec::new();
    for (at, segment) in segments.iter().enumerate() {
        let mut tokens = shell_tokens(segment);
        strip_reserved_words(&mut tokens);
        let matches = strip_launchers(&tokens).is_some_and(|(name, rest)| {
            program_name(name) == program_name(program) && rest == args
        });
        if matches {
            own.push((at, tokens));
        }
    }
    let [(own_at, tokens)] = own.as_slice() else {
        return line.to_string();
    };
    let start = tokens.len() - args.len();
    segments
        .iter()
        .enumerate()
        .map(|(at, segment)| {
            if at == *own_at {
                tokens
                    .iter()
                    .enumerate()
                    .filter(|(pos, _)| *pos < start || !reads[pos - start])
                    .map(|(_, token)| token.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                segment.clone()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where the guard cannot list every directory a command can run in, a
/// path or glob judged from the directories it knows proves nothing
/// (TSK-216 rounds 4 to 6). A command that changes files is refused when a
/// word that could name what it writes could name an enforcement path from
/// some directory (`cd "$d" && rm policy.json`), and so is a write
/// redirect whose target could (`cd "$d" && printf x > policy.json`,
/// TSK-216 rounds 10 and 11); a command proven to only read passes
/// (`cd "$d" && sed -n p policy.json`).
fn unknown_dir_name_violation(
    tokens: &[String],
    redirects: &Redirects,
    level: PolicyLevel,
    line: &str,
    why: &str,
) -> Option<Violation> {
    let why = shown_word(why);
    let redirected = words_of(&redirects.targets);
    if let Some((target, p)) = redirected
        .iter()
        .find_map(|w| word_could_name(w).map(|p| (w, p)))
    {
        return Some(hook_integrity_violation(
            level,
            format!(
                "a redirect runs where the guard cannot tell the directory ({why}), and `{}` could name `{p}` from there",
                shown_word(target)
            ),
        ));
    }
    let (program, args) = strip_launchers(tokens)?;
    let name = basename(program);
    let words = match unknown_dir_use(name, args, line) {
        UnknownDirUse::Reads => return None,
        UnknownDirUse::Uncertain(what) => {
            return Some(hook_integrity_violation(
                level,
                format!(
                    "`{name}` runs where the guard cannot tell the directory ({why}), and {what}"
                ),
            ))
        }
        UnknownDirUse::Words(words) => words,
    };
    let (word, p) = words
        .iter()
        .find_map(|w| word_could_name(w).map(|p| (w, p)))?;
    Some(hook_integrity_violation(
        level,
        format!(
            "`{name}` runs where the guard cannot tell the directory ({why}), and `{}` could name `{p}` from there",
            shown_word(word)
        ),
    ))
}

/// The integrity path a single argument token names, when any. The token is
/// normalized first so equivalent spellings match. An empty token names no
/// path: the commands read `''` as a missing file, never as the cwd.
pub(crate) fn token_integrity_path(token: &str, cwd: &Path, payload_cwd: &Path) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    // Each word brace expansion can make is judged (TSK-216 round 16).
    let Some(words) = word_readings(token) else {
        return Some(BRACE_UNREAD.to_string());
    };
    words
        .iter()
        .find_map(|word| token_integrity_path_spelled(word, cwd, payload_cwd))
}

/// [`token_integrity_path`] for one word after brace expansion.
fn token_integrity_path_spelled(token: &str, cwd: &Path, payload_cwd: &Path) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    // On Windows a named stream (`.git\config:notes`) writes into the file
    // it names, so the file is judged too (hosted run 40693120060).
    if cfg!(windows) {
        let slashed = token.replace('\\', "/");
        let base = crate::portable_path::without_streams(&slashed);
        if base != slashed {
            if let Some(found) = token_integrity_path_spelled(&base, cwd, payload_cwd) {
                return Some(found);
            }
        }
    }
    // A directory the guard cannot resolve (`~-`, `~user`, a value filled
    // in at run time): what follows it is read by name, and a last part
    // filled in at run time counts inside an enforcement directory it
    // follows (`alias/$x` with `alias` linked to `.codeflow`).
    if let Some(rest) = unknown_tilde_rest(token) {
        return word_could_name(rest)
            .or_else(|| rest.is_empty().then_some(BRACE_UNREAD_DIR))
            .map(str::to_string);
    }
    if let Some(tail) = unresolved_tail(token) {
        if let Some(p) = word_could_name(tail) {
            return Some(p.to_string());
        }
        if tail.is_empty() {
            let cut = token
                .rfind(['$', '`', SUBSTITUTED, SUBSTITUTED_BARE])
                .unwrap_or(0);
            if let Some(slash) = token[..cut].rfind('/') {
                let dir = &token[..slash];
                if !dir.is_empty()
                    && unresolved_tail(dir).is_none()
                    && in_enforcement_dir(&integrity_shell_path(dir, cwd)).unwrap_or(true)
                {
                    return Some("repository enforcement files".to_string());
                }
            }
        }
    }
    token_integrity_path_literal(token, cwd, payload_cwd).or_else(|| {
        // A glob is expanded as the shell will, and each path it reaches is
        // judged through symbolic links (TSK-216 round 4).
        if !has_glob(token) {
            return None;
        }
        match glob_integrity(token, cwd, payload_cwd) {
            Ok(found) => found.map(|_| "repository enforcement files".to_string()),
            Err(stop) => Some(stop.reason().to_string()),
        }
    })
}

/// Whether `dir`, resolved through symbolic links, is or lies in one of its
/// repository's enforcement directories (`.codeflow`, `.claude`, `.git`,
/// `.github`, `.codex`, `.grok`), where any entry may be an enforcement
/// file. When `dir` does not yet exist, its longest existing ancestor is
/// canonicalized and checked together with the absent tail components
/// (TSK-1621 AC-3).
fn in_enforcement_dir(dir: &Path) -> Result<bool, String> {
    let mut existing = dir.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while crate::absence::cannot_exist(&existing).map_err(|error| error.to_string())? {
        match existing.components().next_back() {
            Some(std::path::Component::ParentDir) => {
                return Err(format!(
                    "cannot resolve parent traversal in absent path {}",
                    dir.display()
                ));
            }
            Some(std::path::Component::CurDir) => {
                if !existing.pop() {
                    return Ok(false);
                }
            }
            Some(std::path::Component::Normal(name)) => {
                let lowered = name.to_string_lossy().to_lowercase();
                if matches!(
                    lowered.as_str(),
                    ".codeflow" | ".claude" | ".git" | ".github" | ".codex" | ".grok"
                ) {
                    return Ok(true);
                }
                tail.push(name.to_os_string());
                if !existing.pop() {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    let real = std::fs::canonicalize(&existing).map_err(|error| error.to_string())?;
    let Some(repo) = super::repo::open(&real)? else {
        return Ok(false);
    };
    let Some(root) = repo.workdir() else {
        return Ok(false);
    };
    let root = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    let mut full = real;
    for part in tail.into_iter().rev() {
        full.push(part);
    }
    Ok(full.strip_prefix(&root).is_ok_and(|inside| {
        inside.components().next().is_some_and(|first| {
            let name = first.as_os_str().to_string_lossy().to_lowercase();
            matches!(
                name.as_str(),
                ".codeflow" | ".claude" | ".git" | ".github" | ".codex" | ".grok"
            )
        })
    }))
}

/// What a recursive change of a directory the guard cannot resolve is
/// reported as.
const BRACE_UNREAD_DIR: &str =
    "repository enforcement files (a directory the guard cannot resolve)";

/// The integrity path a file-system path (a glob expansion or a `find`
/// candidate) reaches. Text is read as the token it spells. A path that is not
/// valid UTF-8 has no honest token (its storage key holds a NUL and resolves
/// to nothing), so the file-system checks run on the exact path, links
/// followed (OS text rule, issue 79).
fn path_integrity(path: &Path, cwd: &Path, payload_cwd: &Path) -> Option<String> {
    // Slash conversion must not turn a verbatim drive marker into a UNC
    // server named `?`. Read the plain drive spelling before converting.
    let shown =
        crate::portable_path::slashed(&crate::portable_path::without_verbatim(path.to_path_buf()));
    if crate::git::key_is_text(&shown) {
        return token_integrity_path_literal(&shown, cwd, payload_cwd);
    }
    let exact = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    if super::edit_guard::repository_authority_target(&exact, payload_cwd, true) {
        return Some(super::edit_guard::AUTHORITY_PATH.to_string());
    }
    match super::edit_guard::repository_enforcement_target(&exact, payload_cwd, true) {
        Ok(true) => Some("repository enforcement files".to_string()),
        Ok(false) => None,
        Err(error) => Some(error),
    }
}

/// Judge one resolved operand with the writer's protection for files,
/// directory ancestors and registered checkouts. Never expand its text again.
pub(crate) fn resolved_path_integrity(
    path: &Path,
    cwd: &Path,
    payload_cwd: &Path,
) -> Option<String> {
    path_integrity(path, cwd, payload_cwd).or_else(|| {
        checkout_under(path, cwd, payload_cwd, None)
            .map(|checkout| format!("the registered worktree {}", checkout.description()))
    })
}

/// Interpreter operands share the writer's file checks. A project location
/// equal to the current checkout does not itself name a different checkout.
/// Code string fragments also exempt the filesystem root; other ancestors
/// and shell argv operands still receive the registered-checkout check.
pub(crate) fn interpreter_path_integrity(
    path: &Path,
    cwd: &Path,
    payload_cwd: &Path,
    code_literal: Option<&str>,
) -> Option<String> {
    path_integrity(path, cwd, payload_cwd).or_else(|| {
        match super::edit_guard::is_own_checkout_location(path, cwd, code_literal) {
            Ok(true) => None,
            Ok(false) => checkout_under(path, cwd, payload_cwd, None)
                .map(|checkout| format!("the registered worktree {}", checkout.description())),
            Err(why) => Some(format!("cannot read the interpreter's checkout: {why}")),
        }
    })
}

/// [`token_integrity_path`] for the token as written, without expanding a
/// glob in it.
fn token_integrity_path_literal(token: &str, cwd: &Path, payload_cwd: &Path) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    let path = integrity_shell_path(token, cwd);
    // Populated only in expanded_integrity's command-position scope; the
    // original literal pass deliberately cannot see future worktrees.
    if let Some(protected) = PLANNED_CHECKOUTS.with(|roots| {
        roots.borrow().iter().find_map(|root| {
            let (Ok(path), Ok(root)) = (prospective_path(&path), prospective_path(root)) else {
                return Some("cannot compare prospective checkout paths".into());
            };
            let relative = path.strip_prefix(root).ok()?;
            let name = crate::git::GitName::from_os_str(relative.as_os_str());
            let relative = match name.rule_text() {
                Ok(text) => normalize_path(text),
                Err(_) => return Some("unreadable prospective checkout path".into()),
            };
            enforcement_text(&relative)
                .or_else(|| integrity_target(&relative))
                .map(str::to_string)
        })
    }) {
        return Some(protected);
    }
    if super::edit_guard::global_git_config_target(&path, payload_cwd) {
        return Some(super::edit_guard::GIT_CONFIG_AUTHORITY.to_string());
    }
    if super::edit_guard::repository_authority_target(&path, payload_cwd, true) {
        return Some(super::edit_guard::AUTHORITY_PATH.to_string());
    }
    match super::edit_guard::repository_enforcement_target(&path, payload_cwd, true) {
        Ok(true) => return Some("repository enforcement files".to_string()),
        Ok(false) => {}
        Err(error) => return Some(error),
    }
    integrity_target(&normalize_path(token))
        .map(str::to_string)
        .or_else(|| {
            let (Ok(base), Ok(path)) = (
                integrity_disk_case(payload_cwd),
                integrity_disk_case(&cwd.join(token)),
            ) else {
                return Some("repository enforcement paths (cannot read path case)".to_string());
            };
            if let Some(protected) = root_dot_pattern_target(&path) {
                return Some(protected.to_string());
            }
            // A derived absolute path is not a typed scratch-copy exemption.
            // Keep relative spellings (including `..`) relative to the tool cwd.
            let target = path
                .strip_prefix(&base)
                .ok()
                .or_else(|| Path::new(token).is_absolute().then_some(path.as_path()))?;
            integrity_target(&normalize_path(&crate::portable_path::slashed(target)))
                .map(str::to_string)
        })
}

/// Whether a word holds pattern syntax some shell reads at run time: Bash's
/// `*`, `?` and `[`, and the forms the guard reads conservatively
/// ([`conservative_glob`]).
pub(crate) fn has_glob(word: &str) -> bool {
    #[cfg(windows)]
    let word = windows_pattern_body(word);
    word.contains(['*', '?', '[', '^']) || conservative_glob(word)
}

/// A verbatim drive's `?` belongs to the Windows namespace marker, not a
/// shell pattern. Only a complete absolute drive spelling earns this
/// reading; all syntax after the marker still takes the usual glob rules.
/// Kept lexical so the same reader is exercised on non-Windows test hosts.
#[cfg(any(windows, test))]
fn windows_pattern_body(word: &str) -> &str {
    word.strip_prefix(r"\\?\")
        .filter(|rest| {
            let bytes = rest.as_bytes();
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
        })
        .unwrap_or(word)
}

/// Whether a word holds pattern syntax the guard reads conservatively,
/// since a harness may run zsh or turn on extended patterns (TSK-216 round
/// 17): `(` or `)` (extglob groups, zsh groups, alternation and glob
/// qualifiers, which can admit names that start with `.` and apply to
/// every component, as `*/policy.json(D)` does), `^` and `#` (zsh extended
/// globs; a `^` is read per component by [`shell_pattern`] instead), a
/// zsh numeric range `<n-m>` (zsh reads any other `<` or `>` as a
/// redirection, which ends the word), and `**` (any depth). Such a word
/// matches every path below its longest literal directory prefix, at
/// every depth, names that start with `.` included ([`WordGlob`]). zsh's
/// exclusion `pat~other` matches only names `pat` matches, so a `~` after
/// the first character is read by the part before it instead
/// ([`word_readings`]); a Windows short name such as `RUNNER~1` stays a
/// plain name (TSK-216 round 18).
fn conservative_glob(word: &str) -> bool {
    word.contains(['(', ')', '#']) || word.contains("**") || numeric_range(word)
}

/// Whether a word holds a zsh numeric range glob: `<`, optional digits,
/// `-`, optional digits, `>` (`<->`, `<1-9>`).
fn numeric_range(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    (0..chars.len()).any(|at| numeric_range_len(&chars[at..]).is_some())
}

/// The length of the zsh numeric range glob `chars` starts with, when it
/// starts with one. zsh reads it as part of the word, never as a
/// redirection (TSK-216 round 17).
fn numeric_range_len(chars: &[char]) -> Option<usize> {
    if chars.first() != Some(&'<') {
        return None;
    }
    let digits = |from: usize| {
        chars[from..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let dash = 1 + digits(1);
    if chars.get(dash) != Some(&'-') {
        return None;
    }
    let close = dash + 1 + digits(dash + 1);
    (chars.get(close) == Some(&'>')).then_some(close + 1)
}

/// Every word the shell can make of `word` before pathname expansion: each
/// word of its brace expansion ([`brace_words`]), and for one with a `~`
/// after its first character, also the part before that `~`, since zsh's
/// exclusion `pat~other` matches only names `pat` matches (TSK-216 round
/// 18). `None` when the braces are too many to read.
pub(crate) fn word_readings(word: &str) -> Option<Vec<String>> {
    let mut words = brace_words(word)?;
    let excluded: Vec<String> = words
        .iter()
        .filter_map(|w| {
            w.char_indices()
                .skip(1)
                .find(|&(_, c)| c == '~')
                .map(|(at, _)| w[..at].to_string())
        })
        .filter(|w| !w.is_empty())
        .collect();
    words.extend(excluded);
    Some(words)
}

/// The most words one brace expansion yields before the guard stops
/// reading it and refuses instead.
const BRACE_WORD_LIMIT: usize = 64;
/// Most brace groups one word may nest or chain before expansion gives up
/// (`None`, a refusal): bounds the recursion depth of `brace_expand`.
const BRACE_DEPTH_LIMIT: usize = 256;
/// Longest word `brace_expand` reads (`None`, a refusal, past it). It is the
/// longest path the supported systems open, and small enough that the
/// nested-group scan (the square of the length) stays cheap.
const BRACE_WORD_BYTES: usize = 4096;

/// The most `{`, `}` and `,` characters a word may hold for the guard to
/// read its braces; each may have been quoted or escaped (see
/// [`brace_words`]).
const BRACE_CHAR_LIMIT: usize = 10;

/// What a word with braces that the guard does not read is reported as.
const BRACE_UNREAD: &str = "repository enforcement files (a brace expansion too large to read)";

/// Every word the shell's brace expansion can make of `word`, the word
/// itself included; `None` when there are too many to read, and the caller
/// refuses (TSK-216 round 16). The command reader removes quotes and
/// escapes before the guard sees a word, so any `{`, `}` or `,` may have
/// been literal: the words of every such reading are kept, which can only
/// add words. A comma list or a sequence (`{1..3}`, `{a..e..2}`) expands,
/// nested groups included; `${...}` is a parameter, not a brace group. A
/// sequence longer than [`BRACE_WORD_LIMIT`] becomes `*`, which matches at
/// least every word it yields.
fn brace_words(word: &str) -> Option<Vec<String>> {
    if !word.contains('{') {
        return Some(vec![word.to_string()]);
    }
    let marks: Vec<usize> = word
        .char_indices()
        .filter(|(_, c)| matches!(c, '{' | '}' | ','))
        .map(|(at, _)| at)
        .collect();
    if marks.len() > BRACE_CHAR_LIMIT {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    for literal in 0..1_u32 << marks.len() {
        let reading: String = word
            .char_indices()
            .map(|(at, c)| match marks.iter().position(|&m| m == at) {
                Some(k) if literal & (1 << k) != 0 => literal_brace_char(c),
                _ => c,
            })
            .collect();
        for expanded in brace_expand(&reading)? {
            let expanded: String = expanded.chars().map(plain_brace_char).collect();
            if !out.contains(&expanded) {
                if out.len() >= BRACE_WORD_LIMIT * 4 {
                    return None;
                }
                out.push(expanded);
            }
        }
    }
    Some(out)
}

/// A stand-in for a quoted or escaped brace character, which brace
/// expansion passes through as text.
fn literal_brace_char(c: char) -> char {
    match c {
        '{' => '\u{E000}',
        '}' => '\u{E001}',
        _ => '\u{E002}',
    }
}

fn plain_brace_char(c: char) -> char {
    match c {
        '\u{E000}' => '{',
        '\u{E001}' => '}',
        '\u{E002}' => ',',
        c => c,
    }
}

/// Brace expansion of a word whose `{`, `}` and `,` all count, as Bash
/// reads them: the first group from the left expands, then each result in
/// turn. `None` past [`BRACE_WORD_LIMIT`] words.
pub(crate) fn brace_expand(word: &str) -> Option<Vec<String>> {
    fn into(word: &str, out: &mut Vec<String>, depth: usize) -> Option<()> {
        // Each level removes one group, so a word of many groups would
        // recurse as deep as it has groups; past the cap it cannot be read.
        if depth > BRACE_DEPTH_LIMIT {
            return None;
        }
        let Some((open, close, alternatives)) = brace_group(word) else {
            if out.len() >= BRACE_WORD_LIMIT {
                return None;
            }
            out.push(word.to_string());
            return Some(());
        };
        for alternative in alternatives {
            into(
                &[&word[..open], alternative.as_str(), &word[close + 1..]].concat(),
                out,
                depth + 1,
            )?;
        }
        Some(())
    }
    // Each group's interior is scanned again for every nested group, so the
    // work grows with the square of the word; a longer word cannot be read.
    if word.len() > BRACE_WORD_BYTES {
        return None;
    }
    let mut out = Vec::new();
    into(word, &mut out, 0)?;
    Some(out)
}

/// The first brace group in `word` from the left: where it opens and
/// closes, and its alternatives. A `{` whose group holds neither a
/// top-level comma nor a sequence is text, and so is `${...}`.
fn brace_group(word: &str) -> Option<(usize, usize, Vec<String>)> {
    let bytes = word.as_bytes();
    // One pass pairs every `{` with its closing `}` (the first place the
    // depth from that `{` returns to zero). Scanning on from each `{` was
    // quadratic on a long word of unmatched `{` (TSK-1258 sibling sweep).
    let mut pairs = vec![None; bytes.len()];
    let mut open = Vec::new();
    for (at, b) in bytes.iter().enumerate() {
        match b {
            b'{' => open.push(at),
            b'}' => {
                if let Some(start) = open.pop() {
                    pairs[start] = Some(at);
                }
            }
            _ => {}
        }
    }
    let matching = |open: usize| pairs[open];
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'{' {
            at += 1;
            continue;
        }
        let close = matching(at);
        if at > 0 && bytes[at - 1] == b'$' {
            at = close.map_or(at + 1, |c| c + 1);
            continue;
        }
        if let Some(close) = close {
            let inner = &word[at + 1..close];
            let mut pieces = Vec::new();
            let (mut depth, mut start) = (0_usize, 0);
            for (k, b) in inner.bytes().enumerate() {
                match b {
                    b'{' => depth += 1,
                    b'}' => depth = depth.saturating_sub(1),
                    b',' if depth == 0 => {
                        pieces.push(inner[start..k].to_string());
                        start = k + 1;
                    }
                    _ => {}
                }
            }
            if !pieces.is_empty() {
                pieces.push(inner[start..].to_string());
                return Some((at, close, pieces));
            }
            if let Some(sequence) = brace_sequence(inner) {
                return Some((at, close, sequence));
            }
        }
        at += 1;
    }
    None
}

/// The words of a sequence expression (`1..5`, `05..10..2`, `a..e`), or
/// `None` when `inner` is not one. A sequence of more than
/// [`BRACE_WORD_LIMIT`] words is `*`.
fn brace_sequence(inner: &str) -> Option<Vec<String>> {
    let parts: Vec<&str> = inner.split("..").collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let step = match parts.get(2) {
        Some(step) => step.parse::<i64>().ok()?.unsigned_abs().max(1),
        None => 1,
    };
    let as_letter = |s: &str| {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => Some(u32::from(c)),
            _ => None,
        }
    };
    let (words, padded): (Vec<i64>, Option<usize>) = if let (Ok(from), Ok(to)) =
        (parts[0].parse::<i64>(), parts[1].parse::<i64>())
    {
        let zero = |s: &str| s.trim_start_matches(['-', '+']).starts_with('0') && s.len() > 1;
        let width = (zero(parts[0]) || zero(parts[1])).then(|| parts[0].len().max(parts[1].len()));
        (vec![from, to], width)
    } else {
        let from = as_letter(parts[0])?;
        let to = as_letter(parts[1])?;
        (vec![i64::from(from), i64::from(to)], None)
    };
    let (from, to) = (words[0], words[1]);
    let count = from.abs_diff(to) / step + 1;
    if count > BRACE_WORD_LIMIT as u64 {
        return Some(vec!["*".to_string()]);
    }
    let letters = padded.is_none() && parts[0].parse::<i64>().is_err();
    let mut out = Vec::new();
    let mut value = from;
    for _ in 0..count {
        out.push(if letters {
            u32::try_from(value)
                .ok()
                .and_then(char::from_u32)
                .map_or_else(String::new, String::from)
        } else if let Some(width) = padded {
            if value < 0 {
                format!("-{:0>width$}", value.unsigned_abs(), width = width - 1)
            } else {
                format!("{value:0>width$}")
            }
        } else {
            value.to_string()
        });
        let step = i64::try_from(step).unwrap_or(1);
        value += if to >= from { step } else { -step };
    }
    Some(out)
}

/// The part of a word after the last character the shell fills in at run
/// time (`$`, a backquote or a command substitution), when one is there:
/// the words after it are spelled on the line, and the guard reads them by
/// their names alone, as from a directory filled in at run time (TSK-216
/// round 16). `Some("")` when the filled-in part is the last component.
fn unresolved_tail(word: &str) -> Option<&str> {
    let cut = word.rfind(['$', '`', SUBSTITUTED, SUBSTITUTED_BARE])?;
    Some(word[cut..].split_once('/').map_or("", |(_, tail)| tail))
}

/// A tilde prefix the guard cannot resolve to a directory (`~-`, `~user`,
/// `~1`, `~-1`): the rest of the word after it, read by name. `~`, `~/`
/// and `~+` resolve and are not unknown.
fn unknown_tilde_rest(word: &str) -> Option<&str> {
    let rest = word.strip_prefix('~')?;
    let (head, tail) = rest.split_once('/').unwrap_or((rest, ""));
    (!head.is_empty() && head != "+").then_some(tail)
}

/// The most directory entries one glob expansion reads before it stops. It
/// bounds the expanded candidate list. At the limit, only a pattern proved
/// contained in an unprotected directory can use that directory instead.
const GLOB_ENTRY_LIMIT: usize = 4096;
pub(crate) const SECRET_ENTRY_LIMIT: usize = 65_536;

/// Why a glob expansion stopped before it read every entry.
#[derive(Debug, PartialEq, Eq)]
enum GlobStop {
    /// It would read more than [`GLOB_ENTRY_LIMIT`] entries.
    TooManyEntries,
    /// An existing path could not be classified or enumerated.
    Unreadable,
}

impl GlobStop {
    fn reason(&self) -> &'static str {
        match self {
            Self::TooManyEntries => "cannot inspect every glob path: more than 4096 entries",
            Self::Unreadable => "cannot read paths reached through a glob",
        }
    }
}

/// One file-name component of a shell pattern, read so that it matches at
/// least every name the shell would (TSK-216 rounds 13 to 15): the guard's
/// patterns only ever over-approximate.
///
/// - A run of `*` is one `*`, and `?` is any one character.
/// - Outside a bracket expression, a backslash makes the next character
///   literal, as the shell reads it; a trailing backslash is literal.
/// - A bracket expression whose members are only ASCII letters, digits,
///   `.` and `_` keeps its members, which is exactly what the shell
///   matches (`.[ab]*`), when no backslash follows its `[` and no other
///   `]` follows its close. The command reader removes escapes before
///   this reader sees a word, so `[p\\]]` arrives as `[p]]`; a later `]`
///   may be where the shell closes the expression.
/// - Any other `[` with a `]` somewhere after it makes the whole component
///   match every name (`*`): a negation, range, class, equivalence class,
///   collating symbol, nested `[`, backslash, or a close that a class or
///   escape could move ([`bracket_end`]). That can only refuse more, and
///   only for unusual patterns.
/// - A `[` with no `]` after it, and a stray `]`, are literal characters,
///   so colour output such as `e[32mhello` stays literal.
/// - Extended pattern syntax some shells read (`(`, `|`, `^`, `#`, `~`)
///   makes the whole component match every name (TSK-216 round 16).
///
/// The pattern always compiles, so no text becomes an accidental
/// match-everything glob.
fn shell_pattern(text: &str) -> glob::Pattern {
    let chars: Vec<char> = text.chars().collect();
    let every_name = || glob::Pattern::new("*").unwrap_or_default();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                while chars.get(i + 1) == Some(&'*') {
                    i += 1;
                }
                out.push('*');
            }
            '\\' => match chars.get(i + 1) {
                Some(next) => {
                    out.push_str(&glob::Pattern::escape(&next.to_string()));
                    i += 1;
                }
                None => out.push_str(&glob::Pattern::escape("\\")),
            },
            '[' => {
                if !chars[i + 1..].contains(&']') {
                    out.push_str("[[]");
                    i += 1;
                    continue;
                }
                let end = bracket_end(&chars, i, false);
                let plain = end.filter(|&end| {
                    let members = &chars[i + 1..end];
                    bracket_end(&chars, i, true) == Some(end)
                        && !chars[i..].contains(&'\\')
                        && !chars[end + 1..].contains(&']')
                        && !members.is_empty()
                        && members
                            .iter()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
                });
                let Some(end) = plain else {
                    return every_name();
                };
                out.push('[');
                out.extend(&chars[i + 1..end]);
                out.push(']');
                i = end;
            }
            ']' => out.push_str("[]]"),
            // A zsh `^` negation or `~` exclusion after a part of its
            // component matches only names that start with what that part
            // matches, as does the literal word: that part followed by any
            // text, to the end of the component (`HEAD^`, `HEAD~^`).
            '^' | '~' if !out.is_empty() && !out.ends_with('/') => {
                out.push('*');
                while chars.get(i + 1).is_some_and(|next| *next != '/') {
                    i += 1;
                }
            }
            // A zsh `^` negation that opens a component matches any name in
            // that one directory, as `*` does (`^` binds tighter than `/`,
            // zshexpn "Glob Operators"), so `git log ^main` reads the
            // directory's own entries (TSK-1002 Fable review 17).
            '^' => {
                out.push('*');
                while chars.get(i + 1).is_some_and(|next| *next != '/') {
                    i += 1;
                }
            }
            // Extended pattern syntax (extglob groups, zsh alternation,
            // qualifiers, `#` and a leading `~`) matches every name.
            '(' | ')' | '|' | '#' | '~' => return every_name(),
            c => out.push(c),
        }
        i += 1;
    }
    glob::Pattern::new(&out).unwrap_or_else(|_| every_name())
}

/// Where the bracket expression opened at `chars[start]` (a `[`) closes,
/// read the POSIX way: after an optional `!` or `^`, a `]` in first
/// position is a member; `[:name:]`, `[=x=]` and `[.x.]` are whole units,
/// so the `]` inside one never closes the expression; the expression
/// closes at the first `]` after that. With `escapes`, a backslash also
/// makes the next character a plain member, as Bash reads it; without,
/// it is a member itself, as POSIX reads it. `None` when it never closes.
fn bracket_end(chars: &[char], start: usize, escapes: bool) -> Option<usize> {
    let mut at = start + 1;
    if matches!(chars.get(at), Some('!' | '^')) {
        at += 1;
    }
    if chars.get(at) == Some(&']') {
        at += 1;
    }
    while at < chars.len() {
        match chars[at] {
            ']' => return Some(at),
            '\\' if escapes => at += 2,
            '[' if matches!(chars.get(at + 1), Some(':' | '=' | '.')) => {
                let kind = chars[at + 1];
                let close = (at + 2..chars.len().saturating_sub(1))
                    .find(|&k| chars[k] == kind && chars[k + 1] == ']');
                at = close.map_or(at + 1, |k| k + 2);
            }
            _ => at += 1,
        }
    }
    None
}

/// A shell word read as a path pattern from a directory (TSK-216 round
/// 18): the path it names, how many leading components come from that
/// directory or the home directory and so are never read as pattern syntax
/// (a Windows short name such as `RUNNER~1`, or a `(` in a folder name,
/// stays literal there), and whether the word's own text holds syntax read
/// conservatively ([`conservative_glob`]).
struct WordGlob {
    pattern: PathBuf,
    literal: usize,
    conservative: bool,
}

impl WordGlob {
    fn new(word: &str, cwd: &Path) -> Self {
        // Read separators in a complete verbatim drive consistently.
        // Rust treats `/` inside a verbatim path as a name character;
        // shell path arguments also use mixed separators. The conservative
        // reading must reach the same files as the plain spelling.
        #[cfg(windows)]
        let word = if windows_pattern_body(word).len() < word.len() {
            std::borrow::Cow::Owned(word.replace('/', "\\"))
        } else {
            std::borrow::Cow::Borrowed(word)
        };
        #[cfg(windows)]
        let word = word.as_ref();
        let pattern = integrity_shell_path(word, cwd);
        let own = if word == "~" || word == "~+" {
            ""
        } else if let Some(rest) = word.strip_prefix("~+/").or_else(|| word.strip_prefix("~/")) {
            rest
        } else if word.starts_with('$') {
            word.split_once('/').map_or("", |(_, rest)| rest)
        } else {
            word
        };
        let own_parts = Path::new(own)
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .count();
        Self {
            literal: pattern.components().count().saturating_sub(own_parts),
            pattern,
            conservative: conservative_glob(own),
        }
    }

    /// The literal directory the pattern starts from: its components before
    /// the first one of the word's own with pattern syntax.
    fn prefix(&self) -> PathBuf {
        self.pattern
            .components()
            .enumerate()
            .take_while(|(at, c)| {
                *at < self.literal
                    || !matches!(c, std::path::Component::Normal(_))
                    || !has_glob(&c.as_os_str().to_string_lossy())
            })
            .map(|(_, c)| c)
            .collect()
    }

    /// Expand the pattern over the file system, as the shell would before
    /// the command runs. A component of the word with pattern syntax
    /// ([`has_glob`]) is read by [`shell_pattern`], and a name starting with
    /// `.` matches only a component that starts with `.`; matching ignores
    /// case. A word read conservatively matches every path below
    /// [`Self::prefix`], at every depth, names that start with `.` and the
    /// entries of linked directories included, and each wild component then
    /// matches every name, so a `..` after one is followed too (TSK-216
    /// round 17). A name that is not UTF-8 cannot be matched as text, so it
    /// counts as a match of any wildcard component: the result
    /// over-approximates and never panics (TSK-216 round 4). Paths are
    /// joined as written, so a symbolic link in them is resolved by the
    /// caller's file-system-aware check.
    fn expand(&self) -> Result<Vec<PathBuf>, GlobStop> {
        self.expand_with_limit(GLOB_ENTRY_LIMIT)
    }

    /// Whole-component `**` can recurse while retaining the remaining leaf
    /// selector. Other conservative syntax still needs the broader reading.
    fn standard_globstar(&self) -> bool {
        self.pattern
            .components()
            .skip(self.literal)
            .all(|component| {
                let name = crate::git::GitName::from_os_str(component.as_os_str());
                name.rule_text()
                    .is_ok_and(|text| text == "**" || !conservative_glob(text))
            })
    }

    fn expand_with_limit(&self, limit: usize) -> Result<Vec<PathBuf>, GlobStop> {
        let mut read = 0;
        if !self.conservative {
            return expand_components(&self.pattern, self.literal, false, false, &mut read, limit);
        }
        let prefix = self.prefix();
        let mut found = every_path_below_with_limit(&prefix, &mut read, limit)?;
        if self
            .pattern
            .components()
            .skip(prefix.components().count())
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            found.extend(expand_components(
                &self.pattern,
                self.literal,
                true,
                true,
                &mut read,
                limit,
            )?);
        }
        Ok(found)
    }

    /// At the entry limit, an unprotected enclosing directory can stand
    /// for its descendants only after proving the pattern stays inside it.
    fn guarded_paths(&self, cwd: &Path, payload_cwd: &Path) -> Result<Vec<PathBuf>, GlobStop> {
        match self.expand() {
            Err(GlobStop::TooManyEntries) => {
                let prefix = self.prefix();
                let leaves = self
                    .pattern
                    .components()
                    .skip(prefix.components().count())
                    .any(|part| matches!(part, std::path::Component::ParentDir));
                if leaves
                    || resolved_path_integrity(&prefix, cwd, payload_cwd).is_some()
                    || [cwd, payload_cwd].iter().any(|root| {
                        super::edit_guard::holds_enforcement_files(&prefix, root).unwrap_or(true)
                            || super::edit_guard::holds_global_git_config(&prefix, root)
                    })
                    || !glob_prefix_is_contained(&prefix, |_| false)
                {
                    return Err(GlobStop::TooManyEntries);
                }
                Ok(vec![prefix])
            }
            result => result,
        }
    }
}

/// Secret reads cannot replace an incomplete expansion with a safe prefix:
/// a secret leaf may be the entry beyond the budget.
pub(crate) fn secret_glob_paths(word: &str, cwd: &Path) -> Result<Vec<PathBuf>, &'static str> {
    let glob = WordGlob::new(word, cwd);
    let paths = if glob.conservative && glob.standard_globstar() {
        // Recursive expansion includes the one-level Bash reading when
        // globstar is off, without selecting unrelated leaf suffixes.
        expand_components(
            &glob.pattern,
            glob.literal,
            false,
            false,
            &mut 0,
            SECRET_ENTRY_LIMIT,
        )
    } else {
        glob.expand_with_limit(SECRET_ENTRY_LIMIT)
    };
    paths.map_err(|stop| match stop {
        GlobStop::TooManyEntries => "cannot inspect every glob path: more than 65536 entries",
        GlobStop::Unreadable => stop.reason(),
    })
}

/// Search tools walk recursively, so their file selectors use a larger but
/// finite metadata budget. File contents are never opened here.
pub(crate) fn secret_search_paths(
    root: &Path,
    read: &mut usize,
    skip: impl Fn(&Path) -> Result<bool, &'static str>,
) -> Result<Vec<PathBuf>, &'static str> {
    every_path_below_filtered(root, read, SECRET_ENTRY_LIMIT, &|path| {
        skip(path).map_err(|_| GlobStop::Unreadable)
    })
    .map_err(|stop| match stop {
        GlobStop::TooManyEntries => "cannot inspect every search path: more than 65536 entries",
        GlobStop::Unreadable => stop.reason(),
    })
}

/// Stream the prefix's entries without materializing glob candidates.
/// Protected names and links escaping the prefix invalidate containment.
/// Directory traversal stays bounded even for deep or cyclic trees; a flat
/// ordinary build directory can have more files than the expansion limit.
fn glob_prefix_is_contained(prefix: &Path, protected_name: impl Fn(&str) -> bool) -> bool {
    let Ok(base) = std::fs::canonicalize(prefix) else {
        return false;
    };
    let protected_names: Vec<_> = crate::security::actions::table()
        .claude_edit_denies
        .iter()
        .filter_map(|rule| rule.strip_prefix("Edit(/"))
        .filter_map(|path| path.strip_suffix(')'))
        .filter_map(|path| path.split('/').next())
        .collect();
    let mut pending = vec![base.clone()];
    let mut entered = std::collections::HashSet::new();
    while let Some(dir) = pending.pop() {
        if !entered.insert(dir.clone()) {
            continue;
        }
        if entered.len() > GLOB_ENTRY_LIMIT {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return false;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            let name = entry.file_name();
            if name.to_str().is_none_or(|name| {
                protected_name(name)
                    || protected_names
                        .iter()
                        .any(|protected| name.eq_ignore_ascii_case(protected))
                    || integrity_target(&name.to_lowercase()).is_some()
                    || (name.eq_ignore_ascii_case("gitconfig")
                        && dir
                            .file_name()
                            .is_some_and(|name| name.eq_ignore_ascii_case("etc")))
            }) {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            if kind.is_symlink() || kind.is_dir() {
                let Ok(real) = std::fs::canonicalize(entry.path()) else {
                    return false;
                };
                if !real.starts_with(&base) {
                    return false;
                }
                // Contained symbolic links point into the physical tree
                // already being read; do not follow them around a cycle.
                if kind.is_dir() && !entered.contains(&real) {
                    if pending.len() >= GLOB_ENTRY_LIMIT {
                        return false;
                    }
                    pending.push(real);
                }
            }
        }
    }
    true
}

/// Missing paths, paths that cannot exist and known non-directories have no
/// children; unreadable paths cannot certify an empty glob expansion.
fn glob_directory(dir: &Path) -> Result<Option<std::fs::ReadDir>, GlobStop> {
    if crate::absence::cannot_exist(dir).map_err(|_| GlobStop::Unreadable)? {
        return Ok(None);
    }
    let metadata = std::fs::metadata(dir).map_err(|_| GlobStop::Unreadable)?;
    if !metadata.is_dir() {
        return Ok(None);
    }
    std::fs::read_dir(dir)
        .map(Some)
        .map_err(|_| GlobStop::Unreadable)
}

/// Every path at or below `dir`, at every depth: names that start with `.`
/// are included and linked directories are entered, each real directory
/// once.
fn every_path_below_with_limit(
    dir: &Path,
    read: &mut usize,
    limit: usize,
) -> Result<Vec<PathBuf>, GlobStop> {
    every_path_below_filtered(dir, read, limit, &|_| Ok(false))
}

fn every_path_below_filtered(
    dir: &Path,
    read: &mut usize,
    limit: usize,
    skip: &impl Fn(&Path) -> Result<bool, GlobStop>,
) -> Result<Vec<PathBuf>, GlobStop> {
    let mut found = vec![dir.to_path_buf()];
    let mut pending = vec![dir.to_path_buf()];
    let mut entered = std::collections::HashSet::new();
    while let Some(dir) = pending.pop() {
        if let Ok(real) = std::fs::canonicalize(&dir) {
            if !entered.insert(real) {
                continue;
            }
        }
        let Some(entries) = glob_directory(&dir)? else {
            continue;
        };
        for entry in entries {
            let entry = entry.map_err(|_| GlobStop::Unreadable)?;
            *read += 1;
            if *read > limit {
                return Err(GlobStop::TooManyEntries);
            }
            let path = dir.join(entry.file_name());
            if skip(&path)? {
                continue;
            }
            match crate::absence::is_kind(&path, true) {
                Some(true) => pending.push(path.clone()),
                Some(false) => {}
                None => return Err(GlobStop::Unreadable),
            }
            found.push(path);
        }
    }
    Ok(found)
}

/// Expand a startup target's glob `pattern` below the directory `base`
/// using the shell reader's bounded listing. Every component of `base` is
/// literal whatever characters it holds: it is the run directory, the home
/// or a known location, which the shell does not expand. This only expands
/// named targets; it never inspects a copier's source tree.
pub(crate) fn startup_glob_paths(
    base: &Path,
    pattern: &Path,
    match_hidden: bool,
    class: &crate::security::startup::Class,
) -> Option<Vec<PathBuf>> {
    let literal = base.components().count();
    let recursive = pattern.components().any(|part| {
        let text = part.as_os_str().to_string_lossy();
        text.len() > 1 && text.chars().all(|c| c == '*')
    });
    match expand_components(
        &base.join(pattern),
        literal,
        false,
        match_hidden,
        &mut 0,
        GLOB_ENTRY_LIMIT,
    ) {
        // Preserve the startup reader's recursive-glob boundary. A single
        // ordinary component can use its prefix when no class path or
        // anywhere-protected name lies there and no link escapes it.
        Err(GlobStop::TooManyEntries)
            if pattern.components().count() == 1
                && !recursive
                && class.target(base).is_none()
                && class.placement(base).is_none()
                && glob_prefix_is_contained(base, |name| class.knows_name(name)) =>
        {
            Some(vec![base.to_path_buf()])
        }
        result => result.ok(),
    }
}

/// [`WordGlob::expand`] one component at a time; the first `literal`
/// components are never wild. `**` is zero or more directories. With
/// `every_name`, each wild component matches every name, names that start
/// with `.` included.
fn expand_components(
    pattern: &Path,
    literal: usize,
    every_name: bool,
    match_hidden: bool,
    read: &mut usize,
    limit: usize,
) -> Result<Vec<PathBuf>, GlobStop> {
    let options = glob::MatchOptions {
        case_sensitive: false,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let mut current: Vec<PathBuf> = vec![PathBuf::new()];
    for (at, component) in pattern.components().enumerate() {
        let text = component.as_os_str().to_string_lossy();
        let wild = at >= literal
            && matches!(component, std::path::Component::Normal(_))
            && has_glob(&text);
        if !wild {
            for path in &mut current {
                path.push(component);
            }
            continue;
        }
        if text.len() > 1 && text.chars().all(|c| c == '*') {
            // `**`: zero or more directories, as zsh reads it by default
            // and Bash with `globstar` (TSK-216 round 16).
            let mut next = current.clone();
            let mut pending = current.clone();
            while let Some(dir) = pending.pop() {
                let Some(entries) = glob_directory(&dir)? else {
                    continue;
                };
                for entry in entries {
                    let entry = entry.map_err(|_| GlobStop::Unreadable)?;
                    *read += 1;
                    if *read > limit {
                        return Err(GlobStop::TooManyEntries);
                    }
                    let name = entry.file_name();
                    if !every_name
                        && !match_hidden
                        && name.to_str().is_some_and(|n| n.starts_with('.'))
                    {
                        continue;
                    }
                    let path = dir.join(&name);
                    if entry
                        .file_type()
                        .map_err(|_| GlobStop::Unreadable)?
                        .is_dir()
                    {
                        pending.push(path.clone());
                    }
                    next.push(path);
                }
            }
            current = next;
            continue;
        }
        let matcher = shell_pattern(&text);
        let dotted = every_name || match_hidden || text.starts_with('.');
        let mut next = Vec::new();
        for dir in &current {
            let Some(entries) = glob_directory(dir)? else {
                continue;
            };
            for entry in entries {
                let entry = entry.map_err(|_| GlobStop::Unreadable)?;
                *read += 1;
                if *read > limit {
                    return Err(GlobStop::TooManyEntries);
                }
                let name = entry.file_name();
                let keep = every_name
                    || match name.to_str() {
                        Some(text) => {
                            (dotted || !text.starts_with('.'))
                                && matcher.matches_with(text, options)
                        }
                        None => true,
                    };
                if keep {
                    next.push(dir.join(&name));
                }
            }
        }
        current = next;
    }
    let mut found = Vec::new();
    for path in current {
        // A failed leaf read is not an empty expansion. Only proved
        // absence may discard a candidate; other errors fail closed.
        if crate::absence::existing_metadata(&path)
            .map_err(|_| GlobStop::Unreadable)?
            .is_some()
        {
            found.push(path);
        }
    }
    Ok(found)
}

/// What a glob word reaches from `cwd`, judged by the file-system-aware
/// checks: the enforcement path or registered worktree one of its
/// expansions resolves to, symbolic links followed. At the entry limit,
/// only a proved-safe enclosing directory can stand for the expansion.
fn glob_reach(word: &str, cwd: &Path, payload_cwd: &Path) -> Option<String> {
    match glob_integrity(word, cwd, payload_cwd) {
        Ok(found) => found.map(|path| format!("{path} (through `{word}`)")),
        Err(stop) => Some(format!("{} (through `{word}`)", stop.reason())),
    }
}

fn glob_integrity(word: &str, cwd: &Path, payload_cwd: &Path) -> Result<Option<String>, GlobStop> {
    Ok(WordGlob::new(word, cwd)
        .guarded_paths(cwd, payload_cwd)?
        .iter()
        .find_map(|path| resolved_path_integrity(path, cwd, payload_cwd)))
}

/// The enforcement path a relative word could name from a directory the
/// guard cannot determine (TSK-216 round 5). The word is read by its names
/// alone: its components after the last `..`, read as patterns, end an
/// enforcement path (`policy.json`, `pol*`, `../.codeflow/pol*`), or lead
/// into an enforcement directory whose every entry counts
/// (`hooks/pre-commit` under `.git/hooks`). An absolute word, or one from
/// the home directory, does not depend on the directory and is judged as
/// written; an option's value after `=` is read as a word.
pub(crate) fn word_could_name(word: &str) -> Option<&'static str> {
    // A word is read whole, and by the value an option or an assignment
    // gives it: `--output=FILE`, `of=FILE` and, for a short option, its
    // attached operand (`-oFILE`, `-OFILE`), since a program writes there.
    let mut values: Vec<&str> = Vec::new();
    if word.starts_with('-') {
        if let Some((_, value)) = word.split_once('=') {
            values.push(value);
        }
        if !word.starts_with("--") {
            if let Some((at, _)) = word.char_indices().nth(2) {
                values.push(&word[at..]);
            }
        }
    } else {
        values.push(word);
        if let Some((_, value)) = word.split_once('=') {
            values.push(value);
        }
    }
    values.into_iter().find_map(|value| {
        // Each word brace expansion can make is read (TSK-216 round 16).
        let Some(words) = word_readings(value) else {
            return Some(BRACE_UNREAD);
        };
        words.iter().find_map(|w| word_could_name_spelled(w))
    })
}

/// [`word_could_name`] for one word after brace expansion. What follows a
/// part the shell fills in at run time, or a tilde prefix the guard cannot
/// resolve, is read by name too.
fn word_could_name_spelled(value: &str) -> Option<&'static str> {
    let value = unresolved_tail(value)
        .or_else(|| unknown_tilde_rest(value))
        .unwrap_or(value);
    let value = value.strip_prefix("~+/").unwrap_or(value);
    if value.is_empty() || value.starts_with(['/', '~']) {
        return None;
    }
    // A word read conservatively matches every path below its literal
    // prefix, and from an unknown directory that may be any path
    // (TSK-216 round 17).
    if conservative_glob(value) {
        return Some(EVERY_PATH_PATTERN);
    }
    let parts: Vec<&str> = value.split('/').collect();
    let after_parent = parts
        .iter()
        .rposition(|c| *c == "..")
        .map_or(0, |at| at + 1);
    let tail: Vec<&str> = parts[after_parent..]
        .iter()
        .copied()
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    if tail.is_empty() {
        return None;
    }
    let options = glob::MatchOptions {
        case_sensitive: false,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let component_matches = |pattern: &str, name: &str| {
        if has_glob(pattern) {
            (pattern.starts_with('.') || !name.starts_with('.'))
                && shell_pattern(pattern).matches_with(name, options)
        } else {
            pattern.eq_ignore_ascii_case(name)
        }
    };
    ENFORCEMENT_TEXT
        .iter()
        .chain(ENFORCEMENT_DIRS)
        .copied()
        .find(|needle| {
            let names: Vec<&str> = needle.split('/').collect();
            let whole_dir = matches!(
                *needle,
                ".codex" | ".grok" | ".codeflow/git-hooks" | ".git/hooks" | ".git/refs/remotes"
            );
            // The word's first `k` components end the needle (the unknown
            // directory supplies the rest) or hold it whole; any further
            // component must lie inside a whole enforcement directory.
            (1..=tail.len()).any(|k| {
                let head = &tail[..k];
                let n = head.len().min(names.len());
                (k == tail.len() || whole_dir)
                    && head[head.len() - n..]
                        .iter()
                        .zip(&names[names.len() - n..])
                        .all(|(pattern, name)| component_matches(pattern, name))
            })
        })
}

/// What a word read conservatively ([`conservative_glob`]) could name
/// from a directory the guard cannot determine.
const EVERY_PATH_PATTERN: &str =
    "repository enforcement files (a pattern the guard reads as every path)";

/// The most directories [`run_dirs`] lists before it gives up and reports
/// the directory as unknown.
const RUN_DIR_LIMIT: usize = 64;

/// Every directory the commands of a script can run in (TSK-216 round 5).
pub(crate) struct RunDirs {
    /// The starting directory and each one a literal `cd`, `pushd` or
    /// `env -C` on the script can reach from a directory listed before it.
    pub(crate) dirs: Vec<PathBuf>,
    /// Why the list may miss one: a directory filled in at run time, a
    /// program that can move the shell untracked, a move that repeats, or
    /// a rotation that can reach a `pushd -n` directory.
    pub(crate) unknown: Option<String>,
    /// The home `~` and `$HOME` name.
    home: Option<PathBuf>,
}

/// The directories the commands in `segments` can run in, starting from
/// `start`. Each literal directory change is applied, in order, to every
/// directory listed before it, so the list holds wherever the shell can be
/// whatever runs, a pipeline member, a subshell or a shell body included.
/// `pushd -n` alone moves nothing. Bash resolves the directory it stacks
/// only when a rotation or `popd` reaches it, from wherever the shell is
/// then, so once one is stacked a rotation or `popd` makes the directory
/// unknown (TSK-216 round 10). It over-approximates: a command is judged
/// from each listed directory.
pub(crate) fn run_dirs(segments: &[String], start: &Path) -> RunDirs {
    run_dirs_from_home(segments, start, line_home::home())
}

/// [`run_dirs`] with `~` read as `home`: the startup guard passes the home
/// its class is built from, so a `cd ~` lands where the class lives.
pub(crate) fn run_dirs_from_home(
    segments: &[String],
    start: &Path,
    home: Option<PathBuf>,
) -> RunDirs {
    let mut run = RunDirs {
        dirs: vec![start.to_path_buf()],
        unknown: None,
        home,
    };
    let mut stacked = false;
    let mut repeats = false;
    let mut moves = false;
    for segment in segments {
        let mut tokens = command_argv(segment);
        repeats |= tokens.first().is_some_and(|t| {
            matches!(
                t.as_str(),
                "for" | "while" | "until" | "select" | "function"
            ) || t.ends_with("()")
        });
        strip_reserved_words(&mut tokens);
        let Some((program, args)) = strip_launchers(&tokens) else {
            continue;
        };
        let name = basename(program);
        if unresolved_word(program) {
            run.unknown
                .get_or_insert_with(|| "a program filled in at run time".to_string());
            continue;
        }
        if matches!(name, "source" | "." | "eval") {
            run.unknown
                .get_or_insert_with(|| format!("`{name}`, which can move the shell"));
            continue;
        }
        let (launched_to, uncertain) = launcher_effects(&tokens);
        if let Some(why) = uncertain {
            run.unknown.get_or_insert(why);
        }
        // A launcher's directory option resolves `..` through links, as
        // `chdir` does (TSK-1002 review 02, B4); a shell `cd` is logical.
        for target in launched_to {
            moves = true;
            for dir in reach_physical_dirs(target, &mut run) {
                if !add_run_dir(&mut run, dir) {
                    return run;
                }
            }
        }
        let mut moves_to: Vec<&str> = Vec::new();
        match dir_move(name, args) {
            DirMove::To(target) => moves_to.push(target),
            DirMove::Stack => stacked = true,
            DirMove::Rotate => {
                moves = true;
                // Without a `pushd -n` entry the stack holds only
                // directories the shell has been in, which are listed.
                if stacked {
                    run.unknown.get_or_insert_with(|| {
                        "a directory `pushd -n` stacked, which a rotation or `popd` moves to"
                            .to_string()
                    });
                }
            }
            DirMove::Unresolved(operand) => {
                moves = true;
                run.unknown.get_or_insert_with(|| {
                    let shown = shown_word(operand);
                    if unresolved_word(operand) {
                        format!("`{shown}`, a directory filled in at run time")
                    } else {
                        format!("`{name} {shown}`, a directory the guard does not resolve")
                    }
                });
            }
            DirMove::Stay => {}
        }
        for target in moves_to {
            moves = true;
            for dir in reach_dirs(target, &mut run) {
                if !add_run_dir(&mut run, dir) {
                    return run;
                }
            }
        }
    }
    if repeats && moves {
        run.unknown
            .get_or_insert_with(|| "a directory change in a loop or function".to_string());
    }
    run
}

/// Add a directory to the list, unless it is there already. `false`, with
/// the directory marked unknown, once the list is full: it never grows past
/// [`RUN_DIR_LIMIT`] (TSK-216 round 6).
fn add_run_dir(run: &mut RunDirs, dir: PathBuf) -> bool {
    if run.dirs.contains(&dir) {
        return true;
    }
    if run.dirs.len() >= RUN_DIR_LIMIT {
        run.unknown = Some(format!(
            "more than {RUN_DIR_LIMIT} directories the line can move to"
        ));
        return false;
    }
    run.dirs.push(dir);
    true
}

/// The directories a literal move to `target` reaches from each listed
/// directory. A glob, brace or value filled in at run time marks the
/// directory unknown. At most [`RUN_DIR_LIMIT`] are returned.
fn reach_dirs(target: &str, run: &mut RunDirs) -> Vec<PathBuf> {
    if unresolved_word(target) || has_glob(target) || target.contains(['{', '}']) {
        run.unknown.get_or_insert_with(|| {
            format!(
                "`{}`, a directory filled in at run time",
                shown_word(target)
            )
        });
        return Vec::new();
    }
    let mut reached = Vec::new();
    for dir in &run.dirs {
        let path = if target == "~" {
            if let Some(home) = run.home.clone() {
                home
            } else {
                run.unknown
                    .get_or_insert_with(|| "cannot resolve the home directory".to_string());
                continue;
            }
        } else {
            shell_path_with_home(target, dir, run.home.as_deref())
        };
        reached.push(path);
        if reached.len() > RUN_DIR_LIMIT {
            run.unknown = Some(format!(
                "more than {RUN_DIR_LIMIT} directories the line can move to"
            ));
            reached.truncate(RUN_DIR_LIMIT);
            break;
        }
    }
    reached
}

/// [`reach_dirs`] for a launcher's directory option (`env -C`), which the
/// process resolves physically: a parent component after a link is the
/// parent of the link's target ([`crate::security::outward::physical_join`]).
/// A directory that cannot be resolved that way leaves the line's
/// directory unknown.
fn reach_physical_dirs(target: &str, run: &mut RunDirs) -> Vec<PathBuf> {
    let parent = Path::new(target)
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir));
    let lexical = reach_dirs(target, run);
    if !parent || lexical.is_empty() {
        return lexical;
    }
    let spelled = match target.strip_prefix("~/") {
        Some(rest) => match run.home.clone() {
            Some(home) => home.join(rest),
            None => return lexical,
        },
        None => PathBuf::from(target),
    };
    let mut reached = Vec::new();
    for dir in run.dirs.clone() {
        match crate::security::outward::physical_join(&dir, &spelled) {
            Some(path) => reached.push(path),
            None => {
                run.unknown.get_or_insert_with(|| {
                    format!(
                        "`{}`, a directory through a path the guard cannot resolve",
                        shown_word(target)
                    )
                });
            }
        }
    }
    reached
}

/// How a `cd`, `pushd`, `popd` or `chdir` moves the shell.
enum DirMove<'a> {
    /// To its operand, or home for a bare `cd`.
    To(&'a str),
    /// `pushd -n DIR`: DIR goes on the stack, unresolved, and the shell
    /// stays.
    Stack,
    /// A stack rotation (`pushd +1`, `pushd -1`, a bare `pushd`) or a
    /// `popd`: to a directory on the stack.
    Rotate,
    /// To an operand that is not a plain literal path ([`plain_dir`]): the
    /// directory becomes unknown (TSK-216 round 11).
    Unresolved(&'a str),
    /// Nowhere: other programs do not move the shell.
    Stay,
}

/// A `cd` or `pushd` operand the guard resolves as written: no stack
/// reference or other tilde form (`~1`, `~+1`, `~-`, `~user`) beyond `~`
/// and `~/...`, no bare `-`, nothing the shell fills in (`$`, a
/// substitution) and no pattern or brace expansion (TSK-216 round 11).
fn plain_dir(word: &str) -> bool {
    let tilde = word.starts_with('~') && word != "~" && !word.starts_with("~/");
    !(tilde || word == "-" || unresolved_word(word) || has_glob(word) || word.contains('{'))
}

fn dir_move<'a>(name: &str, args: &'a [String]) -> DirMove<'a> {
    if name == "popd" {
        return DirMove::Rotate;
    }
    if !matches!(name, "cd" | "pushd" | "chdir") {
        return DirMove::Stay;
    }
    let stack_index = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit());
    let mut options = true;
    let mut no_change = false;
    for arg in args {
        let word = arg.as_str();
        if options && word == "--" {
            options = false;
            continue;
        }
        if name == "pushd" && word.strip_prefix('+').is_some_and(stack_index) {
            return DirMove::Rotate;
        }
        if options && word.len() > 1 && word.starts_with('-') {
            if name == "pushd" && stack_index(&word[1..]) {
                return DirMove::Rotate;
            }
            no_change |= name == "pushd" && word == "-n";
            continue;
        }
        return if no_change {
            DirMove::Stack
        } else if plain_dir(word) {
            DirMove::To(word)
        } else {
            DirMove::Unresolved(word)
        };
    }
    if name == "pushd" {
        DirMove::Rotate
    } else {
        DirMove::To("~")
    }
}

/// Judge a command from every directory it can run in. Where that list may
/// be incomplete, a command that changes files is also refused when one of
/// its words could name an enforcement path from any directory: expanding
/// it from a listed directory proves nothing (TSK-216 round 5).
fn integrity_write_in_run(
    tokens: &[String],
    redirects: &Redirects,
    level: PolicyLevel,
    run: &RunDirs,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    run.dirs
        .iter()
        .find_map(|dir| integrity_write_violation(tokens, redirects, level, dir, payload_cwd, line))
        .or_else(|| {
            let why = run.unknown.as_deref()?;
            unknown_dir_name_violation(tokens, redirects, level, line, why)
        })
}

fn integrity_shell_path(token: &str, cwd: &Path) -> PathBuf {
    shell_path_with_home(token, cwd, line_home::home().as_deref())
}

/// [`integrity_shell_path`] with `~` and `$HOME` read as `home`.
fn shell_path_with_home(token: &str, cwd: &Path, home: Option<&Path>) -> PathBuf {
    let cwd = crate::portable_path::without_verbatim(cwd.to_path_buf());
    let home = home.map(|path| crate::portable_path::without_verbatim(path.to_path_buf()));
    let home = home.as_deref();
    if token == "~" {
        if let Some(home) = home {
            return home.to_path_buf();
        }
    }
    // `~+` is the directory the command runs in.
    if token == "~+" {
        return cwd.clone();
    }
    if let Some(relative) = token.strip_prefix("~+/") {
        return cwd.join(relative);
    }
    if let Some(relative) = token.strip_prefix("~/") {
        if let Some(home) = home {
            return home.join(relative);
        }
    }
    for name in ["HOME", "XDG_CONFIG_HOME", "GIT_CONFIG_GLOBAL"] {
        let relative = token
            .strip_prefix(&format!("${name}"))
            .or_else(|| token.strip_prefix(&format!("${{{name}}}")));
        if let Some(relative) = relative.filter(|s| s.is_empty() || s.starts_with('/')) {
            let value = if name == "HOME" {
                home.map(|h| h.as_os_str().to_os_string())
            } else {
                std::env::var_os(name)
            };
            if let Some(value) = value {
                return cwd.join(value).join(relative.trim_start_matches('/'));
            }
        }
    }
    cwd.join(crate::portable_path::without_verbatim(PathBuf::from(token)))
}

// Only explicit dot-patterns at a repository root can reach these hidden
// directories; ordinary root globs and patterns below other paths stay ordinary.
// The pattern's own directory decides, wherever the command runs from.
fn root_dot_pattern_target(path: &Path) -> Option<&'static str> {
    let pattern = path.file_name()?;
    let bytes = pattern.as_encoded_bytes();
    if !bytes.starts_with(b".") || !bytes.iter().any(|b| b"*?[{".contains(b)) {
        return None;
    }
    let parent = path.parent()?;
    match crate::absence::cannot_exist(parent) {
        Ok(true) => return None,
        Ok(false) => {}
        Err(_) => return Some("repository root pattern (cannot read directory)"),
    }
    let Ok(parent) = parent.canonicalize() else {
        return Some("repository root pattern (cannot read directory)");
    };
    let info = match super::RepoInfo::discover(&parent) {
        Ok(info) => info?,
        Err(_) => return Some("repository root pattern (cannot read repository)"),
    };
    let Ok(root) = info.root.canonicalize() else {
        return Some("repository root pattern (cannot read root)");
    };
    if parent != root {
        return None;
    }
    let Some(pattern) = pattern.to_str() else {
        // The root pattern cannot be classified as text: refuse it as
        // potentially reaching enforcement, never treat it as absent.
        return Some(".codeflow/");
    };
    INTEGRITY_PREFIXES
        .iter()
        .chain(INTEGRITY_FILES.iter())
        .copied()
        .find(|protected| {
            protected
                .split_once('/')
                .is_some_and(|(root, _)| integrity_glob_matches(pattern, root))
        })
}

// Glob handles stars, questions and brackets. Expand comma braces from the
// innermost pair, without consulting the filesystem or executing the shell.
fn integrity_glob_matches(pattern: &str, name: &str) -> bool {
    if let Some((prefix, tail)) = pattern.rsplit_once('{') {
        if let Some((choices, suffix)) = tail.split_once('}') {
            if choices.contains(',') {
                return choices.split(',').any(|choice| {
                    integrity_glob_matches(&format!("{prefix}{choice}{suffix}"), name)
                });
            }
        }
    }
    shell_pattern(pattern).matches(name)
}

fn integrity_disk_case(path: &Path) -> Result<PathBuf, String> {
    integrity_disk_case_with(path, |real| {
        if let Some(metadata) =
            crate::absence::existing_metadata(real).map_err(|error| error.to_string())?
        {
            super::edit_guard::normalize_case(real, &metadata)?;
        }
        Ok(())
    })
}

fn integrity_disk_case_with(
    path: &Path,
    mut inspect: impl FnMut(&mut PathBuf) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let mut real = PathBuf::new();
    for component in path.components() {
        real.push(component);
        // A prefix is not an entry: `\\?\C:` is incomplete until its root
        // separator arrives. Canonicalizing a plain `C:` can also read the
        // drive's working directory instead of the path we are walking.
        // Inspect names only, as edit_guard::normalized does. Errors on
        // actual entries still propagate, including unreadable ancestors.
        if matches!(
            component,
            std::path::Component::Prefix(_) | std::path::Component::RootDir
        ) {
            continue;
        }
        inspect(&mut real)?;
    }
    Ok(real)
}

fn integrity_target(path: &str) -> Option<&'static str> {
    // A final-component pattern can empty the directory that contains it.
    let target = Path::new(path);
    let path = if target
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(['*', '?', '[', '{']))
    {
        target.parent().and_then(Path::to_str).unwrap_or(path)
    } else {
        path
    };
    INTEGRITY_PREFIXES
        .iter()
        .chain(INTEGRITY_FILES.iter())
        .copied()
        .find(|protected| {
            is_path_targeted(path, protected)
                || Path::new(protected)
                    .ancestors()
                    .skip(1)
                    .filter_map(Path::to_str)
                    .filter(|ancestor| !ancestor.is_empty())
                    .any(|ancestor| {
                        // An ancestor must be the whole target, not a prefix of
                        // an ordinary file such as `.codeflow/notes.md`.
                        (path == ancestor || path.ends_with(&format!("/{ancestor}")))
                            && is_path_targeted(path, ancestor)
                    })
        })
}

/// The integrity path named by any argument in `args`.
fn arg_integrity_path(args: &[String], cwd: &Path, payload_cwd: &Path) -> Option<String> {
    args.iter()
        .find_map(|a| token_integrity_path(a, cwd, payload_cwd))
}

/// The targets the redirections of one shell command can write, read from
/// its text with quote provenance, so a quoted `">x"` is text (TSK-216
/// round 11). A redirection is a read only when it is provably `<`, `<<`,
/// `<<-`, `<<<` or a descriptor copy or close (`N>&M`, `>&N`, `N<&M`,
/// `N>&-`, `N<&-`). Every other operator, `>`, `>>`, `>|`, `&>`, `&>>`,
/// `<>`, `{name}>` or one attached mid-word (`x>file`) included, opens its
/// target for writing. A process substitution (`>(...)`, `<(...)`) is a
/// command, judged as one, not a redirection.
///
/// Line continuations are joined first, as the shell joins them (TSK-216
/// round 12). The reader does not read ANSI-C or locale quoting (`$'...'`,
/// `$"..."`): on a command that holds either and a `>`, every word is kept
/// in [`Redirects::unread`] and judged by name.
pub(crate) fn redirect_writes(segment: &str) -> Redirects {
    let joined = join_continuations(&decode_dollar_quotes(segment));
    if (joined.contains("$'") || joined.contains("$\"")) && joined.contains('>') {
        let unread = line_words(&joined.replace(['\'', '"', '$', '\\'], " "))
            .map(str::to_string)
            .collect();
        return Redirects {
            targets: Vec::new(),
            patterns: Vec::new(),
            unread,
        };
    }
    let (targets, patterns) = redirect_targets(&joined);
    Redirects {
        targets,
        patterns,
        unread: Vec::new(),
    }
}

/// What the redirections of one command can write ([`redirect_writes`]).
#[derive(Default)]
pub(crate) struct Redirects {
    /// The targets of its write redirections, read as written.
    pub(crate) targets: Vec<String>,
    /// Whether the shell may expand each target as a pathname pattern.
    patterns: Vec<bool>,
    /// Every word of a command whose quoting the reader does not read:
    /// any of them may be a write target, so each is judged by name.
    pub(crate) unread: Vec<String>,
}

/// `text` with each unquoted ANSI-C string `$'...'` replaced by its decoded
/// text in single quotes, and each locale string `$"..."` by the plain double
/// quoted one, so a redirect target such as `$HOME/$'\\x2ezshrc'` is read
/// as the path the shell passes.
fn decode_dollar_quotes(text: &str) -> String {
    if !text.contains("$'") && !text.contains("$\"") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let (mut single, mut double) = (false, false);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if !single => {
                out.push(c);
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '\'' if !double => {
                single = !single;
                out.push(c);
            }
            '"' if !single => {
                double = !double;
                out.push(c);
            }
            '$' if !single && !double => match chars.clone().next() {
                Some('\'') => {
                    chars.next();
                    let body = ansi_c_text(&mut chars);
                    out.push('\'');
                    out.push_str(&body.replace('\'', "'\\''"));
                    out.push('\'');
                }
                // A locale string is an ordinary double-quoted one.
                Some('"') => {}
                _ => out.push(c),
            },
            _ => out.push(c),
        }
    }
    out
}

/// `text` with each backslash-newline outside single quotes removed, as the
/// shell removes line continuations before it reads a command.
fn join_continuations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut single, mut double) = (false, false);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => match chars.next() {
                Some('\n') => continue,
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                    continue;
                }
                None => {}
            },
            _ => {}
        }
        out.push(c);
    }
    out
}

fn redirect_targets(segment: &str) -> (Vec<String>, Vec<bool>) {
    let chars: Vec<char> = segment.chars().collect();
    let mut targets = Vec::new();
    let mut patterns = Vec::new();
    let (mut single, mut double) = (false, false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => i += 1,
            '<' | '>' if !single && !double && chars.get(i) != Some(&'(') => {
                let (writes, after) = redirect_operator(&chars, i - 1);
                let (target, end) = redirect_word(&chars, after);
                // zsh reads a numeric range (`<1-9>`) as part of the
                // target word, and Bash as two more redirections, so the
                // text after the operator is read again for Bash's
                // reading too (TSK-216 round 17).
                i = if numeric_range(&target) { after } else { end };
                if writes(&target) {
                    let raw: String = chars[after..end].iter().collect();
                    patterns.push(
                        command_argv_patterns(&raw)
                            .1
                            .first()
                            .copied()
                            .unwrap_or(true),
                    );
                    targets.push(target);
                }
            }
            _ => {}
        }
    }
    (targets, patterns)
}

/// The redirection operator starting at `at`: whether it writes the target
/// that follows, and where that target starts.
fn redirect_operator(chars: &[char], at: usize) -> (fn(&str) -> bool, usize) {
    fn never(_: &str) -> bool {
        false
    }
    fn always(_: &str) -> bool {
        true
    }
    // `>&N`, `>&N-` and `>&-` copy, move or close a descriptor; `>&file`
    // writes the file.
    fn unless_copy(target: &str) -> bool {
        let fd = target.strip_suffix('-').unwrap_or(target);
        !(target == "-" || (!fd.is_empty() && fd.chars().all(|c| c.is_ascii_digit())))
    }
    let next = |n: usize| chars.get(at + n).copied();
    if chars[at] == '<' {
        return match (next(1), next(2)) {
            (Some('<'), Some('<' | '-')) => (never, at + 3),
            (Some('<' | '&'), _) => (never, at + 2),
            (Some('>'), _) => (always, at + 2),
            _ => (never, at + 1),
        };
    }
    match next(1) {
        // csh's `>>&file` appends both streams.
        Some('>' | '|') if next(2) == Some('&') => (always, at + 3),
        Some('>' | '|') => (always, at + 2),
        Some('&') => (unless_copy, at + 2),
        _ => (always, at + 1),
    }
}

/// The word after a redirection operator, quotes removed, and where it
/// ends: blanks before it are skipped, and it stops at an unquoted blank
/// or shell metacharacter.
fn redirect_word(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start;
    while chars.get(i).is_some_and(|c| matches!(c, ' ' | '\t')) {
        i += 1;
    }
    let mut word = String::new();
    let (mut single, mut double) = (false, false);
    // Parentheses in the word are part of it (`out(D)`, `(a|b)/x`), as
    // zsh reads them; a `>(` written together never reaches here (TSK-216
    // rounds 17 and 18).
    let mut parens = 0usize;
    while let Some(&c) = chars.get(i) {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => {
                // An incomplete escape contributes no character, but its
                // cursor still ends at the input boundary. Keep the known
                // target prefix for conservative integrity inspection.
                if let Some(&escaped) = chars.get(i + 1) {
                    i += 1;
                    word.push(escaped);
                }
            }
            '(' if !single && !double => {
                parens += 1;
                word.push(c);
            }
            ')' if !single && !double && parens > 0 => {
                parens -= 1;
                word.push(c);
            }
            '<' if !single && !double && numeric_range_len(&chars[i..]).is_some() => {
                let len = numeric_range_len(&chars[i..]).unwrap_or(1);
                word.extend(&chars[i..i + len]);
                i += len - 1;
            }
            c if !single
                && !double
                && (shell_blank(c) || matches!(c, '<' | '>' | '|' | ';' | '&' | '(' | ')')) =>
            {
                break;
            }
            c => word.push(c),
        }
        i += 1;
    }
    (word, i)
}

// Find's traversal roots are separate from predicate operands and -exec data.
fn find_mutating_roots(args: &[String]) -> Option<&[String]> {
    let start = args
        .iter()
        .take_while(|arg| matches!(arg.as_str(), "-H" | "-L" | "-P"))
        .count();
    let rest = &args[start..];
    let end = rest
        .iter()
        .position(|arg| arg.starts_with('-') || matches!(arg.as_str(), "!" | "("))
        .unwrap_or(rest.len());
    let roots = &rest[..end];
    let mut at = end;
    while let Some(arg) = rest.get(at) {
        match arg.as_str() {
            "-delete" => return Some(roots),
            "-exec" | "-execdir" => {
                let tail = &rest[at + 1..];
                let end = tail
                    .iter()
                    .position(|arg| matches!(arg.as_str(), ";" | "+"))
                    .unwrap_or(tail.len());
                if strip_launchers(&tail[..end])
                    .is_some_and(|(program, _)| matches!(program_name(program), "rm" | "chmod"))
                {
                    return Some(roots);
                }
                at += end + 1;
            }
            "-name" | "-iname" | "-path" | "-ipath" | "-wholename" | "-iwholename" | "-regex"
            | "-iregex" | "-type" | "-xtype" | "-user" | "-group" | "-uid" | "-gid" | "-perm"
            | "-size" | "-links" | "-inum" | "-mtime" | "-mmin" | "-atime" | "-amin" | "-ctime"
            | "-cmin" | "-newer" | "-anewer" | "-cnewer" | "-newermt" | "-maxdepth"
            | "-mindepth" | "-printf" | "-fprint" | "-fprint0" | "-fls" => at += 1,
            "-fprintf" => at += 2,
            _ => {}
        }
        at += 1;
    }
    None
}

/// Whether an `rm` removes directories recursively (`-r`, `-R`, inside a
/// cluster, or `--recursive`), reading options up to `--`.
fn rm_recursive(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| {
            arg == "--recursive"
                || arg
                    .strip_prefix('-')
                    .is_some_and(|flags| !flags.starts_with('-') && flags.contains(['r', 'R']))
        })
}

/// The operands of a command that takes options then paths: every
/// non-option word, and every word after `--`.
fn rm_operands(args: &[String]) -> Vec<&str> {
    let mut operands = Vec::new();
    let mut options = true;
    for arg in args {
        if options && arg == "--" {
            options = false;
        } else if !options || !arg.starts_with('-') || arg == "-" {
            operands.push(arg.as_str());
        }
    }
    operands
}

// ---------------------------------------------------------------------------
// the text floor (TSK-216 review round 2)
// ---------------------------------------------------------------------------

/// Enforcement paths as a command line spells them. A command that can
/// change files and names one of these anywhere in its text (a `sed`
/// script, a `find` action, a `sh -c` string, a producer piped into
/// `xargs`) is refused. This floor is new hardening over 3.0.0's
/// command-specific checks, which it must keep: the precise readings below
/// may clear a match they prove harmless, never remove it otherwise.
/// A path built at run time, which no argument spells, is past this floor;
/// the OS sandbox's write denies are the backstop there.
const ENFORCEMENT_TEXT: &[&str] = &[
    ".codeflow/policy.json",
    ".codeflow/project.toml",
    ".codeflow/git-hooks",
    ".claude/settings.json",
    ".claude/settings.local.json",
    ".git/hooks",
    ".git/config",
    ".git/packed-refs",
    ".git/refs/remotes",
    ".github/workflows/codeflow-ci.yml",
    ".codex",
    ".grok",
];

/// Directories that hold enforcement paths, matched only when the text
/// names the directory itself (`.codeflow`, `.codeflow/`, `.codeflow/*`).
const ENFORCEMENT_DIRS: &[&str] = &[
    ".codeflow",
    ".claude",
    ".git",
    ".github/workflows",
    ".github",
];

/// The folders linked worktrees live in, matched when the text names the
/// folder or one entry of it (`.worktrees`, `.worktrees/<name>`).
const WORKTREE_DIRS: &[&str] = &[".claude/worktrees", ".worktrees"];

/// Programs that only read the paths they are given, so running them
/// through `find -exec` or `xargs` changes nothing. None of them has an
/// output-file or command-running mode: `sort -o`, `uniq IN OUT`, `xxd IN
/// OUT`, `file -C` and `rg --pre` write files or run commands, so those
/// programs are judged as writers (TSK-216 round 3).
const READ_ONLY_PROGRAMS: &[&str] = &[
    "echo",
    "printf",
    "grep",
    "egrep",
    "fgrep",
    "cat",
    "head",
    "tail",
    "wc",
    "ls",
    "stat",
    "test",
    "[",
    "true",
    "false",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "du",
    "diff",
    "cmp",
    "od",
    "hexdump",
    "strings",
    "jq",
    "md5",
    "md5sum",
    "shasum",
    "sha1sum",
    "sha256sum",
];

fn path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// The text after each place `needle` occurs in `text` as the start of a
/// path, not inside a longer name.
fn path_mentions<'t>(text: &'t str, needle: &'t str) -> impl Iterator<Item = &'t str> + 't {
    text.match_indices(needle).filter_map(move |(at, _)| {
        if text[..at].chars().next_back().is_some_and(path_char) {
            return None;
        }
        Some(&text[at + needle.len()..])
    })
}

/// Whether `after` ends a name: the end, or a character no name holds.
fn ends_name(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_none_or(|c| !path_char(c) && c != '/')
}

/// Whether `after`, the text after a directory name, leaves it naming the
/// directory itself: nothing more, a trailing `/`, or a glob over it.
fn names_whole_dir(after: &str) -> bool {
    ends_name(after)
        || after
            .strip_prefix('/')
            .is_some_and(|rest| ends_name(rest) || rest.starts_with(['*', '?', '[', '{']))
}

/// Text as the file system reads the paths in it: quotes removed, `//`
/// and `/./` collapsed, and lower case, since a case-insensitive file
/// system (the macOS default) reads `.CODEFLOW` as `.codeflow`.
fn canonical_text(text: &str) -> String {
    let mut out: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"'))
        .collect::<String>()
        .to_lowercase();
    loop {
        let next = out.replace("//", "/").replace("/./", "/");
        if next == out {
            return out;
        }
        out = next;
    }
}

/// The enforcement path `text` names, when it names one, in any spelling
/// [`canonical_text`] makes equal.
fn enforcement_text(text: &str) -> Option<&'static str> {
    enforcement_text_spelled(text).or_else(|| {
        // Each word brace expansion can make of a word (TSK-216 round 16).
        line_words(text)
            .filter(|word| word.contains('{'))
            .find_map(|word| match brace_words(word) {
                None => Some(BRACE_UNREAD),
                Some(words) => words
                    .iter()
                    .filter(|w| w.as_str() != word)
                    .find_map(|w| enforcement_text_spelled(w)),
            })
    })
}

/// [`enforcement_text`] for text as written, without brace expansion.
fn enforcement_text_spelled(text: &str) -> Option<&'static str> {
    let text = canonical_text(text);
    let text = text.as_str();
    ENFORCEMENT_TEXT
        .iter()
        .copied()
        .find(|needle| {
            path_mentions(text, needle).any(|after| ends_name(after) || after.starts_with('/'))
        })
        .or_else(|| {
            ENFORCEMENT_DIRS
                .iter()
                .copied()
                .find(|needle| path_mentions(text, needle).any(names_whole_dir))
        })
}

/// The worktree folder `text` names, as itself or as one entry of it.
fn worktree_text(text: &str) -> Option<&'static str> {
    let text = canonical_text(text);
    let text = text.as_str();
    WORKTREE_DIRS.iter().copied().find(|needle| {
        path_mentions(text, needle).any(|after| {
            names_whole_dir(after)
                || after.strip_prefix('/').is_some_and(|rest| {
                    let name = rest.len() - rest.trim_start_matches(path_char).len();
                    name > 0 && names_whole_dir(&rest[name..])
                })
        })
    })
}

/// The enforcement path a command line names, as text or through a glob
/// word that reaches one from `cwd` once expanded and resolved
/// (`.codeflow/pol*`, `alias/pol*` through a symbolic link, `.*`).
/// Uses parser quote provenance (`quoted_literal = true`) so quoted text,
/// patterns, and `echo` arguments are never expanded as globs (TSK-1621).
pub(crate) fn line_names(line: &str, cwd: &Path, payload_cwd: &Path) -> Option<String> {
    line_names_where(line, cwd, payload_cwd, &|_| true, true)
}

/// Each word of `line` as [`line_names`] reads it: as split at blanks and
/// as the shell reads it (quotes and escapes removed, `policy"".json`),
/// and the value of an assignment (`x=alias/policy.json`), before brace
/// expansion.
pub(crate) fn line_path_words(line: &str) -> Vec<String> {
    kept_line_read(
        line,
        |reads| &mut reads.path_words,
        || {
            note_segment_line_read();
            read_line_path_words(line).into()
        },
    )
    .to_vec()
}

fn read_line_path_words(line: &str) -> Vec<String> {
    let tokens: Vec<String> = line_expansion(line)
        .segments
        .iter()
        .flat_map(|segment| shell_tokens(segment))
        .collect();
    line_words(line)
        .map(str::to_string)
        .chain(tokens)
        .flat_map(|word| {
            let value = word
                .split_once('=')
                .filter(|(name, _)| assignment_name(name))
                .map(|(_, value)| value.to_string());
            std::iter::once(word.clone()).chain(value)
        })
        .collect()
}

/// Line evidence with the parser's expansion provenance. Raw fragments
/// still supply literal name evidence; only parsed shell words expand.
pub(crate) fn line_path_readings(line: &str) -> Vec<(String, bool)> {
    kept_line_read(
        line,
        |reads| &mut reads.path_readings,
        || {
            note_segment_line_read();
            read_line_path_readings(line).into()
        },
    )
    .to_vec()
}

fn read_line_path_readings(line: &str) -> Vec<(String, bool)> {
    let parsed_words = line_expansion(line)
        .segments
        .iter()
        .flat_map(|segment| shell_words(segment))
        .collect::<Vec<_>>();
    // When any expansion on the line stands unquoted (`word.splits`), POSIX
    // shell performs pathname globbing on the expanded value, so an assigned
    // value holding glob syntax (`p='alias/pol*'; cp x $p`) must still be
    // expanded as a pattern (TSK-1621 AC-21).
    let any_splits = parsed_words.iter().any(|word| word.splits);
    let tokens = parsed_words
        .into_iter()
        .map(|word| (word.text, word.pattern))
        .collect::<Vec<_>>();
    line_words(line)
        .map(|word| (word.to_string(), false))
        .chain(tokens)
        .flat_map(|(word, pattern)| {
            let value = word
                .split_once('=')
                .filter(|(name, _)| assignment_name(name))
                .map(|(_, value)| (value.to_string(), pattern || any_splits));
            std::iter::once((word, pattern)).chain(value)
        })
        .collect()
}

/// The paths a glob word reaches, or its proved-safe enclosing directory
/// at the entry limit. Each word is expanded once; other failures refuse.
pub(crate) fn glob_paths(
    word: &str,
    cwd: &Path,
    payload_cwd: &Path,
) -> Result<Vec<PathBuf>, &'static str> {
    WordGlob::new(word, cwd)
        .guarded_paths(cwd, payload_cwd)
        .map_err(|stop| stop.reason())
}

/// [`line_names`] that resolves a plain word only when `worth` says its
/// path may be an enforcement path, so a caller with a cheap test of its
/// own skips the file system reads for the rest (TSK-302 review F4). The
/// text check is unchanged. With `quoted_literal`, expansion follows the
/// parser's quote provenance; git-guard's own reading keeps it off.
pub(crate) fn line_names_where(
    line: &str,
    cwd: &Path,
    payload_cwd: &Path,
    worth: &dyn Fn(&Path) -> bool,
    quoted_literal: bool,
) -> Option<String> {
    if let Some(p) = enforcement_text(line) {
        return Some(p.to_string());
    }
    // Each word, as split at blanks and as the shell reads it, and the
    // value of an assignment, after brace expansion: a glob is expanded,
    // and a plain path is resolved through symbolic links (TSK-216 round
    // 16).
    let words = if quoted_literal {
        line_path_readings(line)
    } else {
        line_path_words(line)
            .into_iter()
            .map(|word| (word, true))
            .collect()
    };
    let found = words.iter().find_map(|(word, pattern)| {
        let Some(words) = (if *pattern {
            word_readings(word)
        } else {
            Some(vec![word.clone()])
        }) else {
            return Some(BRACE_UNREAD.to_string());
        };
        words.iter().find_map(|w| {
            if has_glob(w) && *pattern {
                glob_reach(w, cwd, payload_cwd)
            } else {
                let path = integrity_shell_path(w, cwd);
                if w.is_empty() || !worth(&path) {
                    return None;
                }
                match super::edit_guard::repository_enforcement_target(&path, payload_cwd, false) {
                    Ok(true) => Some(format!("repository enforcement files (through `{w}`)")),
                    Ok(false) => None,
                    Err(error) => {
                        Some(format!("cannot read repository enforcement paths: {error}"))
                    }
                }
            }
        })
    });
    found
}

/// Whether `name` is a shell variable name, as on the left of `=` in an
/// assignment.
fn assignment_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Raw words split at blanks and shell operators for conservative name
/// detection. Only `shell_words` removes shell quote framing.
fn line_words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| {
        shell_blank(c) || matches!(c, '|' | ';' | '&' | '(' | ')' | '<' | '>' | '\0')
    })
    .filter(|w| !w.is_empty())
}

/// Whether the shell fills in part of `word` when the command runs: a
/// variable, or a command substitution the tokenizer cut out.
pub(crate) fn unresolved_word(word: &str) -> bool {
    word.contains(['$', '`']) || has_substitution(word)
}

/// The enforcement path the command line names, when one of `args` is
/// filled in by the shell: the value may come from that text
/// (`p=<path>; rm "$p"`, `"$(echo <path>)"`).
fn unresolved_names_enforcement<'a>(
    args: impl IntoIterator<Item = &'a String>,
    line: &str,
    cwd: &Path,
    payload_cwd: &Path,
) -> Option<String> {
    args.into_iter()
        .any(|arg| unresolved_word(arg))
        .then(|| line_names(line, cwd, payload_cwd))
        .flatten()
}

fn read_only_program(tokens: &[String]) -> bool {
    strip_launchers(tokens).is_some_and(|(program, _)| {
        let name = basename(program);
        READ_ONLY_PROGRAMS.contains(&name) && !is_shell(name)
    })
}

/// A variable the line does not set, read from the guard's own
/// environment: every other occurrence of the name on the line must be an
/// expansion of it.
fn environment_value(name: &str, line: &str, _cwd: &Path) -> Option<std::ffi::OsString> {
    let bare = line.match_indices(name).any(|(at, _)| {
        let before = &line[..at];
        let after = &line[at + name.len()..];
        let word_start = !before
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let word_end = !after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        word_start && word_end && !before.ends_with('$') && !before.ends_with("${")
    });
    if bare {
        return None;
    }
    // Shell-managed values belong to the consuming command's state, never
    // to the hook process. HOME is resolved by line_home and the shared reader.
    if crate::security::composed::paths::shell_managed(name) {
        None
    } else {
        std::env::var_os(name)
    }
}

/// The paths a destructive command's target word names, or `None` when
/// the guard cannot resolve it: a command substitution, a variable the line
/// sets or a brace expansion. A glob is expanded against the file system.
/// Failed glob reads and environment decoding return an error, which callers
/// refuse even when no protected path is known.
fn resolve_targets(token: &str, cwd: &Path, line: &str) -> Result<Option<Vec<PathBuf>>, String> {
    if token.contains('`') || token.contains("$(") || has_substitution(token) {
        return Ok(None);
    }
    let mut text = String::new();
    let mut rest = token;
    while let Some(at) = rest.find('$') {
        text.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, used) = if let Some(braced) = after.strip_prefix('{') {
            let Some(end) = braced.find('}') else {
                return Ok(None);
            };
            (&braced[..end], end + 2)
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], end)
        };
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Ok(None);
        }
        let Some(value) = environment_value(name, line, cwd) else {
            return Ok(None);
        };
        text.push_str(
            value
                .to_str()
                .ok_or_else(|| format!("environment value {name} is not valid UTF-8"))?,
        );
        rest = &after[used..];
    }
    text.push_str(rest);
    if text.contains('{') && (text.contains(',') || text.contains("..")) {
        return Ok(None);
    }
    if text.contains(['*', '?', '[']) {
        return WordGlob::new(&text, cwd)
            .expand()
            .map(Some)
            .map_err(|error| match error {
                GlobStop::Unreadable => format!("cannot read target glob `{text}`"),
                GlobStop::TooManyEntries => format!("target glob `{text}` has too many entries"),
            });
    }
    if (text == "~" || text.starts_with("~/")) && line_home::home().is_none() {
        return Err("cannot resolve the home directory".to_string());
    }
    Ok(Some(vec![integrity_shell_path(&text, cwd)]))
}

/// A recursive delete of a registered worktree, or of a directory holding
/// one, removes a live checkout with its uncommitted work and enforcement
/// files (TSK-216 review finding 1).
enum CheckoutReach {
    Path(PathBuf),
    Hidden(PathBuf),
    Unreadable(String),
}

impl CheckoutReach {
    fn description(&self) -> String {
        match self {
            Self::Path(path) => path.display().to_string(),
            Self::Hidden(path) => format!("hidden checkout {}", path.display()),
            Self::Unreadable(why) => format!("cannot read registered worktrees: {why}"),
        }
    }
}

fn checkout_delete_violation(
    level: PolicyLevel,
    what: &str,
    checkout: &CheckoutReach,
) -> Violation {
    let message = match checkout {
        CheckoutReach::Path(path) => format!(
            "{what} would delete the registered worktree `{}` with its work and enforcement files",
            path.display()
        ),
        CheckoutReach::Hidden(path) => format!(
            "{what} would remove hidden checkout `{}`; {}",
            path.display(),
            super::repo::registration_error("its registration is absent")
        ),
        CheckoutReach::Unreadable(why) => {
            format!("{what}: cannot read registered worktrees: {why}")
        }
    };
    Violation::new(
        "git.hook_integrity",
        level,
        message,
        match checkout {
            CheckoutReach::Path(_) => crate::remedy::WORKTREE_DELETE.remedy(),
            CheckoutReach::Hidden(_) | CheckoutReach::Unreadable(_) => {
                crate::remedy::HOOK_INTEGRITY.remedy()
            }
        },
    )
}

fn checkout_under(
    path: &Path,
    cwd: &Path,
    payload_cwd: &Path,
    except: Option<&Path>,
) -> Option<CheckoutReach> {
    let absolute = cwd.join(path);
    // Prospective roots are available only in expanded_integrity's scoped pass.
    if let Some(root) = PLANNED_CHECKOUTS.with(|roots| {
        roots
            .borrow()
            .iter()
            .find(|root| {
                except != Some(root.as_path())
                    && match (prospective_path(root), prospective_path(&absolute)) {
                        (Ok(root), Ok(path)) => root.starts_with(path),
                        _ => true,
                    }
            })
            .cloned()
    }) {
        return Some(CheckoutReach::Path(root));
    }
    for root in [cwd, payload_cwd] {
        match super::edit_guard::registered_checkout_under(path, root, except) {
            Ok(Some(super::edit_guard::Checkout::Registered(path))) => {
                return Some(CheckoutReach::Path(path))
            }
            Ok(Some(super::edit_guard::Checkout::Hidden(path))) => {
                return Some(CheckoutReach::Hidden(path))
            }
            Ok(None) => {}
            Err(error) => return Some(CheckoutReach::Unreadable(error)),
        }
    }
    None
}

/// Judge the targets of a command that deletes directories (TSK-216 review
/// round 2): a target that resolves to a registered worktree or a directory
/// holding one is refused, and so is one the guard cannot resolve, where
/// registered worktrees live under the checkout or the text names their
/// folder. `except` is a checkout the command never deletes, such as the
/// one `git clean` cleans.
fn worktree_delete_check(
    what: &str,
    targets: &[&str],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
    except: Option<&Path>,
) -> Option<Violation> {
    let held = match super::edit_guard::holds_registered_worktrees(cwd) {
        Ok(held) => held,
        Err(error) => {
            return Some(hook_integrity_violation(
                level,
                format!("cannot read registered worktrees: {error}"),
            ))
        }
    };
    for target in targets.iter().filter(|t| !t.is_empty()) {
        match resolve_targets(target, cwd, line) {
            Err(error) => return Some(hook_integrity_violation(level, error)),
            Ok(Some(paths)) => {
                if let Some(checkout) = paths
                    .iter()
                    .find_map(|path| checkout_under(path, cwd, payload_cwd, except))
                {
                    return Some(checkout_delete_violation(level, what, &checkout));
                }
            }
            Ok(None) if held || worktree_text(target).is_some() => {
                return Some(Violation::new(
                    "git.hook_integrity",
                    level,
                    format!(
                        "{what} would delete `{target}`, which the guard cannot resolve to a path, where registered worktrees live; it is judged as deleting one"
                    ),
                    crate::remedy::WORKTREE_DELETE.remedy(),
                ));
            }
            Ok(None) => {}
        }
    }
    None
}

/// `git clean` (git-clean(1)); long options take any unambiguous prefix
/// (`--for`).
const GIT_CLEAN_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('d', Arity::Flag),
        ('f', Arity::Flag),
        ('i', Arity::Flag),
        ('n', Arity::Flag),
        ('q', Arity::Flag),
        ('e', Arity::Value),
        ('x', Arity::Flag),
        ('X', Arity::Flag),
    ],
    long: &[
        ("--force", Arity::Flag),
        ("--interactive", Arity::Flag),
        ("--dry-run", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--exclude", Arity::Value),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git clean` with force given twice removes untracked directories that
/// are other repositories, which is what a linked worktree inside the
/// checkout is. A dry run deletes nothing.
fn git_clean_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    let parsed = parse_options(args, &GIT_CLEAN_OPTIONS);
    let force = parsed
        .sequence
        .iter()
        .filter(|seen| matches!(seen, Seen::Short('f') | Seen::Long("--force", _)))
        .count();
    let dry_run = parsed.has_short(&['n']) || parsed.has_long("--dry-run");
    let mut paths = parsed.operands;
    if force < 2 || dry_run {
        return None;
    }
    if paths.is_empty() {
        paths.push(".");
    }
    let own = super::edit_guard::checkout_root_of(cwd);
    worktree_delete_check(
        "`git clean -ff`",
        &paths,
        level,
        cwd,
        payload_cwd,
        line,
        own.as_deref(),
    )
}

/// A `sh -c` script with its positional parameters written in (`$0` to
/// `$9`, `${N}`, `$@`, `$*`), so `sh -c 'rm "$1"' _ <path>` is judged as
/// `rm <path>`.
fn bind_positional(script: &str, params: &[String]) -> String {
    let word = |value: &str| {
        if value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-:~+,@%=".contains(c))
        {
            value.to_string()
        } else {
            format!("'{}'", value.replace('\'', r"'\''"))
        }
    };
    let all = params
        .iter()
        .skip(1)
        .map(|p| word(p))
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = script
        .replace("\"$@\"", &all)
        .replace("\"$*\"", &all)
        .replace("$@", &all)
        .replace("$*", &all);
    for n in (0..=9).rev() {
        let value = params.get(n).map_or(String::new(), |p| word(p));
        out = out
            .replace(&format!("${{{n}}}"), &value)
            .replace(&format!("${n}"), &value);
    }
    out
}

/// A command run for its paths by `find -exec` or `xargs`: judged as the
/// guard judges it written on its own, and a `sh -c` script inside it as
/// the commands of that script with its positional parameters bound.
fn wrapped_violation(
    tokens: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    if let Some((program, args)) = strip_launchers(tokens) {
        if is_shell(basename(program)) {
            if let Some(script) = shell_c_argument(args) {
                let params = args
                    .iter()
                    .position(|arg| std::ptr::eq(arg, script))
                    .map_or(&[][..], |at| &args[at + 1..]);
                let bound = bind_positional(script, params);
                // The body runs where the launchers in front of its shell
                // put it, and follows its own directory changes.
                let start = launcher_effects(tokens)
                    .0
                    .iter()
                    .fold(cwd.to_path_buf(), |dir, change| {
                        integrity_shell_path(change, &dir)
                    });
                let segments = expand_commands(&bound);
                let run = run_dirs(&segments, &start);
                return segments.iter().find_map(|segment| {
                    integrity_write_in_run(
                        &shell_tokens(segment),
                        &redirect_writes(segment),
                        level,
                        &run,
                        payload_cwd,
                        line,
                    )
                });
            }
        }
    }
    integrity_write_violation(tokens, &Redirects::default(), level, cwd, payload_cwd, line)
}

/// The argument indices of `sed` that a grammar reads as input files.
fn sed_operand_indices_in(args: &[String], spec: &OptionSpec) -> Vec<usize> {
    let parsed = parse_options(args, spec);
    let scripted = parsed.has_short(&['e', 'f'])
        || parsed.has_long("--expression")
        || parsed.has_long("--file");
    let skip = usize::from(!scripted);
    parsed.operand_indices.into_iter().skip(skip).collect()
}

/// The arguments of `sed` that a grammar reads as input files.
fn sed_operands_in<'a>(args: &'a [String], spec: &OptionSpec) -> Vec<&'a str> {
    sed_operand_indices_in(args, spec)
        .into_iter()
        .map(|at| args[at].as_str())
        .collect()
}

/// The largest `sed -f` script the guard reads; a larger one is refused.
const SED_SCRIPT_LIMIT: u64 = 1 << 24;

/// The parsed shell words of the `sed` command's arguments on `line`:
/// `None` when the command cannot be found in one place on the line.
fn sed_args_words(line: &str, args: &[String]) -> Option<Vec<ShellWord>> {
    let mut own = None;
    for segment in &line_expansion(line).segments {
        let words = shell_words(segment);
        let mut tokens: Vec<String> = words.iter().map(|w| w.text.clone()).collect();
        strip_reserved_words(&mut tokens);
        let matches = strip_launchers(&tokens)
            .is_some_and(|(program, rest)| program_name(program) == "sed" && rest == args);
        if matches {
            if own.is_some() {
                return None;
            }
            own = Some(words);
        }
    }
    let mut words = own?;
    let start = words.len().checked_sub(args.len())?;
    Some(words.split_off(start))
}

/// Whether the shell fills in part of each argument of the `sed` command on
/// `line` that has these arguments: `None` when the command cannot be
/// found in one place on the line.
fn sed_args_fill(line: &str, args: &[String]) -> Option<Vec<bool>> {
    Some(
        sed_args_words(line, args)?
            .into_iter()
            .map(|word| word.fills())
            .collect(),
    )
}

/// The arguments of a `sed` that are script text, as both grammars read
/// them, and that the shell leaves alone: written in single quotes or with
/// nothing to expand. Where the position on the line cannot be established,
/// a script is literal only when its text holds no `$`, backtick or
/// substitution.
fn literal_sed_scripts(line: &str, args: &[String]) -> Vec<bool> {
    let scripts = sed_script_flags(args);
    if !scripts.contains(&true) {
        return scripts;
    }
    let fills = sed_args_fill(line, args);
    scripts
        .iter()
        .enumerate()
        .map(|(at, script)| {
            *script
                && match &fills {
                    Some(fills) => !fills[at],
                    None => !unresolved_word(&args[at]),
                }
        })
        .collect()
}

/// Whether a literal `sed` file operand resolves outside every repository and
/// outside every enforcement path (TSK-1621 AC-19). Fails closed (`false`)
/// for unresolved words, globs, parent traversal in absent tails, or paths
/// whose repository status cannot be established.
fn sed_operand_outside_repo_and_enforcement(file: &str, cwd: &Path, payload_cwd: &Path) -> bool {
    if file.is_empty()
        || unresolved_word(file)
        || unresolved_tail(file).is_some()
        || has_glob(file)
        || token_integrity_path(file, cwd, payload_cwd).is_some()
    {
        return false;
    }
    let mut probe = integrity_shell_path(file, cwd);
    while !probe.exists() {
        match probe.components().next_back() {
            Some(std::path::Component::Normal(_) | std::path::Component::CurDir) => {
                if !probe.pop() {
                    return false;
                }
            }
            // Fail closed on `..` (ParentDir), root, prefix, or empty paths.
            _ => return false,
        }
    }
    let Ok(real) = std::fs::canonicalize(&probe) else {
        return false;
    };
    let dir = if real.is_file() {
        real.parent().unwrap_or(&real)
    } else {
        &real
    };
    matches!(super::repo::open(dir), Ok(None))
}

/// Whether `script` is parsed cleanly by `sed_script::read_script` as passive
/// data that writes no secondary file and executes no shell command
/// (TSK-1621 AC-19).
fn passive_sed_script(script: &str) -> bool {
    let reading = crate::security::sed_script::read_script(script);
    reading.unmodelled.is_none()
        && reading.writes.is_empty()
        && reading.shorter.is_empty()
        && reading.commands.is_empty()
        && !reading.complex
}

/// Whether `arg` is a script text argument in `spec`.
fn is_sed_script_arg_in(args: &[String], arg: &str, spec: &OptionSpec) -> bool {
    sed_script_pieces(args, spec).into_iter().any(|piece| {
        matches!(
            piece,
            SedPiece::Text(text)
                if std::ptr::eq(text.as_ptr(), arg.as_ptr()) && text.len() == arg.len()
        )
    })
}

/// The text floor for `sed`: any argument that names an enforcement path
/// refuses, script and option values included, so a `w`, `W` or GNU `e`
/// command and a comment alike count. The one clearance is a plain read:
/// without `-i`, a name that both grammars read as an input file. A `-f`
/// script is read and judged the same way; one read from the input is
/// judged by the rest of the command line.
fn sed_text_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    let reads = sed_read_flags(args);
    let scripts = literal_sed_scripts(line, args);
    let words = sed_args_words(line, args);
    let fills: Option<Vec<bool>> = words
        .as_ref()
        .map(|words| words.iter().map(ShellWord::fills).collect());
    let outside_for = |spec: &OptionSpec| -> bool {
        let operands = sed_operands_in(args, spec);
        !operands.is_empty()
            && operands
                .iter()
                .all(|file| sed_operand_outside_repo_and_enforcement(file, cwd, payload_cwd))
    };
    let gnu_outside = outside_for(&SED_OPTIONS);
    let bsd_outside = outside_for(&BSD_SED_OPTIONS);
    let passive_outside_script = |at: usize, arg: &String| -> bool {
        let is_literal = match &words {
            Some(words) => words.get(at).is_some_and(|w| !w.pattern && !w.fills()),
            None => !unresolved_word(arg),
        };
        if !is_literal
            || !passive_sed_script(arg)
            || token_integrity_path_literal(arg, cwd, payload_cwd).is_some()
        {
            return false;
        }
        let in_gnu = is_sed_script_arg_in(args, arg, &SED_OPTIONS);
        let in_bsd = is_sed_script_arg_in(args, arg, &BSD_SED_OPTIONS);
        (in_gnu || in_bsd) && (!in_gnu || gnu_outside) && (!in_bsd || bsd_outside)
    };
    let unread = || {
        args.iter()
            .enumerate()
            .filter(|(at, arg)| !(reads[*at] || passive_outside_script(*at, arg)))
            .map(|(_, arg)| arg)
    };
    if let Some((arg, p)) = unread().find_map(|arg| enforcement_text(arg).map(|p| (arg, p))) {
        return Some(hook_integrity_violation(
            level,
            format!("`sed` names the enforcement path `{p}` in `{arg}`, where its script or in-place edit can write it"),
        ));
    }
    // A script the shell leaves alone is data: it is neither a word the
    // shell fills in nor text to read as paths (issue 147). Likewise, an
    // argument the shell leaves alone (such as a single-quoted regex address
    // containing `$` under `sed -i '/^import ...$/d' file`) is not filled in
    // by the shell (TSK-1703).
    let has_filled = args.iter().enumerate().any(|(at, arg)| {
        !reads[at]
            && !scripts[at]
            && match &fills {
                Some(fills) => fills[at],
                None => unresolved_word(arg),
            }
    });
    let any_scripts = sed_any_script_flags(args);
    let drop_scripts: Vec<bool> = scripts
        .iter()
        .enumerate()
        .map(|(at, both)| {
            *both
                || (any_scripts[at]
                    && words.as_ref().is_some_and(|words| {
                        let w = &words[at];
                        !w.pattern && !w.fills()
                    }))
        })
        .collect();
    let without_scripts = line_without_reads(line, "sed", args, &drop_scripts);
    if has_filled {
        if let Some(p) = line_names(&without_scripts, cwd, payload_cwd) {
            return Some(hook_integrity_violation(
                level,
                format!("`sed` takes a word the shell fills in, and the command line names the enforcement path `{p}`"),
            ));
        }
    }
    // The rest of the line, without the files this `sed` only reads and the
    // scripts it runs.
    let quiet: Vec<bool> = reads
        .iter()
        .zip(&scripts)
        .map(|(read, script)| *read || *script)
        .collect();
    let elsewhere = line_without_reads(line, "sed", args, &quiet);
    let line = elsewhere.as_str();
    for spec in SED_GRAMMARS {
        for file in parse_options(args, spec).values_of('f', "--file") {
            let why = if matches!(file, "-" | "/dev/stdin") {
                line_names(line, cwd, payload_cwd).map(|p| {
                    format!("reads its script from its input, and the command line names `{p}`")
                })
            } else {
                match read_sed_script(file, cwd) {
                    SedRead::Read(text) => enforcement_text(&text)
                        .map(|p| format!("runs the script file `{file}`, which names `{p}`")),
                    SedRead::Unreadable { file, why } => {
                        Some(format!("cannot read script `{file}`: {why}"))
                    }
                }
            };
            if let Some(why) = why {
                return Some(hook_integrity_violation(level, format!("`sed` {why}")));
            }
        }
    }
    None
}

/// The `-name` and `-iname` patterns a path must all match to reach a
/// `find` action, read from the expression before that action only, or
/// `None` when that part can select a path in a way the guard does not
/// model (`-o`, `!`, `-not`, `(`, path or regex tests), so every path may
/// reach it.
pub(crate) fn find_name_filter(args: &[String]) -> Option<Vec<(String, bool)>> {
    let mut names = Vec::new();
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        match arg.as_str() {
            "-o" | "-or" | "!" | "-not" | "(" | "-path" | "-ipath" | "-wholename"
            | "-iwholename" | "-regex" | "-iregex" | "-lname" | "-ilname" => return None,
            "-name" | "-iname" => {
                names.push((args.get(at + 1)?.clone(), arg == "-iname"));
                at += 1;
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                while args.get(at).is_some_and(|a| a != ";" && a != "+") {
                    at += 1;
                }
            }
            _ => {}
        }
        at += 1;
    }
    (!names.is_empty()).then_some(names)
}

pub(crate) fn find_name_matches(filter: Option<&[(String, bool)]>, path: &Path) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    if path.file_name().is_some_and(|n| n == "*") {
        return true;
    }
    // OS text rule (issue 79): a candidate is a name read from disk, which
    // need not be valid UTF-8. A single-character wildcard consumes one byte
    // in the C locale but one replacement character in the lossy spelling, so
    // the lossy answer cannot rule such a name out: it stays a candidate
    // (protection kept) unless the pattern is literals and `*` only.
    let lossy = path.file_name().map(std::ffi::OsStr::to_string_lossy);
    let invalid = path.file_name().is_some_and(|name| name.to_str().is_none());
    let name = lossy.unwrap_or_else(|| path.to_string_lossy());
    filter.iter().all(|(pattern, insensitive)| {
        let options = glob::MatchOptions {
            case_sensitive: !insensitive,
            ..glob::MatchOptions::new()
        };
        if invalid && pattern.contains(['?', '[', '\\']) {
            return true;
        }
        shell_pattern(pattern).matches_with(&name, options)
    })
}

/// The `find` primaries that take the next word as their value, which is
/// never an action, however it is spelled (`-name -delete`).
const FIND_VALUE_PRIMARIES: &[&str] = &[
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-wholename",
    "-iwholename",
    "-regex",
    "-iregex",
    "-lname",
    "-ilname",
    "-type",
    "-xtype",
    "-user",
    "-group",
    "-uid",
    "-gid",
    "-perm",
    "-size",
    "-links",
    "-inum",
    "-samefile",
    "-mtime",
    "-mmin",
    "-atime",
    "-amin",
    "-ctime",
    "-cmin",
    "-used",
    "-fstype",
    "-context",
    "-maxdepth",
    "-mindepth",
    "-printf",
    "-files0-from",
    "-regextype",
];

/// The actions of a `find` expression, read in order (TSK-216): the
/// primaries it runs, with the value of a primary that takes one skipped,
/// and the command of each `-exec`, `-execdir`, `-ok` or `-okdir`, whose
/// words are its own and never primaries.
fn find_expression(args: &[String]) -> (Vec<&str>, Vec<&[String]>) {
    let mut actions = Vec::new();
    let mut commands = Vec::new();
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let word = arg.as_str();
        match word {
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                let tail = &args[at + 1..];
                let len = tail
                    .iter()
                    .position(|a| matches!(a.as_str(), ";" | "+"))
                    .unwrap_or(tail.len());
                commands.push(&tail[..len]);
                at += len + 1;
            }
            "-fprintf" => {
                actions.push(word);
                at += 2;
            }
            "-fprint" | "-fprint0" | "-fls" => {
                actions.push(word);
                at += 1;
            }
            _ if FIND_VALUE_PRIMARIES.contains(&word) || word.starts_with("-newer") => at += 1,
            _ if word.starts_with('-') => actions.push(word),
            _ => {}
        }
        at += 1;
    }
    (actions, commands)
}

/// Whether a `find` expression changes files: a `-delete` or output-file
/// action, or a command that is not read-only. A word that is a primary's
/// value or a command's argument is never an action.
fn find_mutates(args: &[String]) -> bool {
    let (actions, commands) = find_expression(args);
    actions
        .iter()
        .any(|a| matches!(*a, "-delete" | "-fprint" | "-fprint0" | "-fprintf" | "-fls"))
        || commands
            .into_iter()
            .any(|command| !read_only_program(command))
}

/// Judge what a `find` does to the paths it visits. First the text floor:
/// a `find` that changes files and names an enforcement path anywhere is
/// refused, as is one that follows symbolic links (`-L`, `-follow`), reads
/// its starting points from a file that names one, or starts from a target
/// it cannot resolve where worktrees live. Then each action in expression
/// order: every path holding enforcement state or a registered worktree
/// that the starting points reach and the `-name` tests before the action
/// let through is put in place of `{}` and judged as a direct command; an
/// `-execdir` command runs from that path's own directory.
#[allow(clippy::too_many_lines)] // One pass over the find expression.
fn find_action_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    let skip = args
        .iter()
        .take_while(|arg| matches!(arg.as_str(), "-H" | "-L" | "-P"))
        .count();
    let follows = args[..skip].iter().any(|a| a == "-L") || args.iter().any(|a| a == "-follow");
    let rest = &args[skip..];
    let end = rest
        .iter()
        .position(|arg| arg.starts_with('-') || matches!(arg.as_str(), "!" | "("))
        .unwrap_or(rest.len());
    let starts: Vec<&str> = if end == 0 {
        vec!["."]
    } else {
        rest[..end].iter().map(String::as_str).collect()
    };
    if find_mutates(rest) {
        for start in &starts {
            let candidate = prospective_path(&integrity_shell_path(start, cwd));
            let planned = PLANNED_CHECKOUTS.with(|roots| {
                roots
                    .borrow()
                    .iter()
                    .find(|root| match (prospective_path(root), &candidate) {
                        (Ok(root), Ok(start)) => root.starts_with(start),
                        _ => true,
                    })
                    .cloned()
            });
            if let Some(root) = planned {
                return Some(checkout_delete_violation(
                    level,
                    "`find` may delete a prospective checkout",
                    &CheckoutReach::Path(root),
                ));
            }
        }
        // A search pattern in a command it runs names nothing (TSK-380).
        let (searched, patterns) = line_without_patterns("find", args, line);
        let words: Vec<&String> = rest
            .iter()
            .enumerate()
            .filter(|(at, _)| !patterns.contains(&(skip + at)))
            .map(|(_, word)| word)
            .collect();
        if let Some(p) = words
            .iter()
            .find_map(|a| enforcement_text(a))
            .map(str::to_string)
            .or_else(|| unresolved_names_enforcement(words, &searched, cwd, payload_cwd))
        {
            return Some(hook_integrity_violation(
                level,
                format!("`find` names the enforcement path `{p}` in a command that changes files"),
            ));
        }
        if follows {
            return Some(hook_integrity_violation(
                level,
                "`find -L` follows symbolic links the guard does not map, in a command that changes files".to_string(),
            ));
        }
        if let Some(at) = rest.iter().position(|a| a == "-files0-from") {
            let text = match rest.get(at + 1).map(String::as_str) {
                Some("-") | None => {
                    return Some(hook_integrity_violation(
                        level,
                        "cannot read find starting points from stdin".to_string(),
                    ))
                }
                Some(file) => match std::fs::read_to_string(cwd.join(file)) {
                    Ok(text) => text,
                    Err(error) => {
                        return Some(hook_integrity_violation(
                            level,
                            format!("cannot read find starting points from {file}: {error}"),
                        ))
                    }
                },
            };
            if let Some(p) = enforcement_text(&text).or_else(|| worktree_text(&text)) {
                return Some(hook_integrity_violation(
                    level,
                    format!("`find -files0-from` reads starting points that name `{p}`, in a command that changes files"),
                ));
            }
        }
        if let Some(v) = worktree_delete_check(
            "`find`",
            &starts
                .iter()
                .copied()
                .filter(|start| !matches!(resolve_targets(start, cwd, line), Ok(Some(_))))
                .collect::<Vec<_>>(),
            level,
            cwd,
            payload_cwd,
            line,
            None,
        ) {
            return Some(v);
        }
    }
    // The shell expands a glob starting point before `find` runs.
    // A starting point whose braces cannot all be read refuses, never reads
    // as the unexpanded word (TSK-1258).
    let mut readings = Vec::new();
    for start in &starts {
        match word_readings(start) {
            Some(words) => readings.extend(words),
            None => {
                return Some(hook_integrity_violation(
                    level,
                    "cannot read find targets: a brace expansion in a starting point is too large to read".to_string(),
                ))
            }
        }
    }
    let start_paths: Vec<PathBuf> = readings
        .into_iter()
        .flat_map(|start| {
            let glob = WordGlob::new(&start, cwd);
            if has_glob(&start) {
                glob.expand().unwrap_or_else(|_| vec![glob.prefix()])
            } else {
                vec![glob.pattern]
            }
        })
        .collect();
    let mut reachable = Vec::new();
    for start in &start_paths {
        match super::edit_guard::find_candidates(start, payload_cwd) {
            Ok(paths) => reachable.extend(paths),
            Err(error) => {
                return Some(hook_integrity_violation(
                    level,
                    format!("cannot read find targets: {error}"),
                ))
            }
        }
    }
    let mut at = end;
    while let Some(arg) = rest.get(at) {
        let filter = find_name_filter(&rest[..at]);
        let candidates = || {
            reachable
                .iter()
                .filter(|path| find_name_matches(filter.as_deref(), path))
        };
        match arg.as_str() {
            "-delete" => {
                for candidate in candidates() {
                    if let Some(checkout) = checkout_under(candidate, cwd, payload_cwd, None) {
                        return Some(checkout_delete_violation(
                            level,
                            "`find -delete`",
                            &checkout,
                        ));
                    }
                    let shown = crate::portable_path::slashed(candidate);
                    let reach = if crate::git::key_is_text(&shown) {
                        token_integrity_path(&shown, cwd, payload_cwd)
                    } else {
                        path_integrity(candidate, cwd, payload_cwd)
                    };
                    if let Some(p) = reach {
                        return Some(hook_integrity_violation(
                            level,
                            format!("`find -delete` would delete the integrity path `{p}`"),
                        ));
                    }
                }
            }
            "-fprint" | "-fprint0" | "-fprintf" | "-fls" => {
                if let Some(p) = rest
                    .get(at + 1)
                    .and_then(|file| token_integrity_path(file, cwd, payload_cwd))
                {
                    return Some(hook_integrity_violation(
                        level,
                        format!("`find {arg}` writes the integrity path `{p}`"),
                    ));
                }
                at += if arg == "-fprintf" { 2 } else { 1 };
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                let in_dir = matches!(arg.as_str(), "-execdir" | "-okdir");
                let tail = &rest[at + 1..];
                let len = tail
                    .iter()
                    .position(|arg| matches!(arg.as_str(), ";" | "+"))
                    .unwrap_or(tail.len());
                let command = &tail[..len];
                let literal: Vec<String> = command.iter().filter(|t| *t != "{}").cloned().collect();
                let mut dirs = vec![cwd.to_path_buf()];
                dirs.extend(start_paths.iter().cloned());
                if in_dir {
                    dirs.extend(candidates().filter_map(|c| c.parent().map(Path::to_path_buf)));
                }
                for dir in &dirs {
                    if let Some(v) = wrapped_violation(&literal, level, dir, payload_cwd, line) {
                        return Some(v);
                    }
                }
                if command.iter().any(|t| t.contains("{}")) {
                    for candidate in candidates() {
                        let (shown, dir) = match (in_dir, candidate.parent(), candidate.file_name())
                        {
                            (true, Some(parent), Some(name)) => (
                                format!("./{}", crate::portable_path::slashed(Path::new(name))),
                                parent.to_path_buf(),
                            ),
                            _ => (crate::portable_path::slashed(candidate), cwd.to_path_buf()),
                        };
                        let substituted: Vec<String> =
                            command.iter().map(|t| t.replace("{}", &shown)).collect();
                        if let Some(v) =
                            wrapped_violation(&substituted, level, &dir, payload_cwd, line)
                        {
                            return Some(v);
                        }
                    }
                }
                at += len + 1;
            }
            "-name" | "-iname" | "-path" | "-ipath" | "-wholename" | "-iwholename" | "-regex"
            | "-iregex" | "-type" | "-xtype" | "-user" | "-group" | "-uid" | "-gid" | "-perm"
            | "-size" | "-links" | "-inum" | "-mtime" | "-mmin" | "-atime" | "-amin" | "-ctime"
            | "-cmin" | "-newer" | "-anewer" | "-cnewer" | "-newermt" | "-maxdepth"
            | "-mindepth" | "-printf" | "-files0-from" => at += 1,
            _ => {}
        }
        at += 1;
    }
    None
}

/// The command an `xargs` runs, GNU and BSD options read.
pub(crate) fn xargs_command(args: &[String]) -> Option<&[String]> {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if arg == "--" {
            at += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, value) = long
                .split_once('=')
                .map_or((long, None), |(n, v)| (n, Some(v)));
            if value.is_none()
                && [
                    "arg-file",
                    "delimiter",
                    "max-args",
                    "max-procs",
                    "max-chars",
                    "process-slot-var",
                ]
                .iter()
                .any(|full| full.starts_with(name) && name.len() >= 3)
            {
                at += 1;
            }
            at += 1;
            continue;
        }
        let cluster = &arg[1..];
        for (offset, letter) in cluster.char_indices() {
            let attached = &cluster[offset + letter.len_utf8()..];
            match letter {
                'I' | 'J' | 'a' | 'd' | 'E' | 'L' | 'n' | 'P' | 's' | 'R' | 'S' => {
                    if attached.is_empty() {
                        at += 1;
                    }
                    break;
                }
                'i' | 'e' | 'l' => break,
                _ => {}
            }
        }
        at += 1;
    }
    args.get(at..).filter(|c| !c.is_empty())
}

#[cfg(test)]
thread_local! {
    /// How many times a check of one segment expanded or re-read its whole
    /// line (TSK-1050): [`own_literal`], the write checks and the path-word
    /// readers.
    static SEGMENT_LINE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whether [`kept_line_read`] reads every line afresh, for tests that
    /// compare kept readings and verdicts with uncached ones.
    static LINE_READS_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many times [`line_names_ripgrep_config`] read a whole line.
    static RIPGREP_LINE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// What the guard reads from a line's text alone, for one guard
    /// evaluation (TSK-1050), present only while a
    /// [`super::edit_guard::RepoFactsScope`] is open.
    pub(super) static LINE_READS: std::cell::RefCell<Option<LineReads>> =
        const { std::cell::RefCell::new(None) };
}

/// The readings of a line that depend on its text alone, keyed by that
/// text. The checks of one segment ask for them for every segment of a
/// line, and each reading expands or tokenizes the whole line, so a long
/// chain did quadratic work. A kept reading is the one a new read gives;
/// outside a scope every call reads the line again.
#[derive(Default)]
pub(super) struct LineReads {
    ripgrep: std::collections::HashMap<String, bool>,
    expansions: std::collections::HashMap<String, std::rc::Rc<Expanded>>,
    argvs: std::collections::HashMap<String, std::rc::Rc<[Vec<String>]>>,
    commands: std::collections::HashMap<String, std::rc::Rc<[LineCommand]>>,
    assignments: std::collections::HashMap<String, std::rc::Rc<[(String, String)]>>,
    path_words: std::collections::HashMap<String, std::rc::Rc<[String]>>,
    path_readings: std::collections::HashMap<String, std::rc::Rc<[(String, bool)]>>,
}

/// The reading `field` keeps for `line`, or `read`'s, kept for the rest of
/// the scope. `read` runs with no borrow held, so it may ask for another
/// reading of the line.
fn kept_line_read<T: Clone>(
    line: &str,
    field: fn(&mut LineReads) -> &mut std::collections::HashMap<String, T>,
    read: impl FnOnce() -> T,
) -> T {
    #[cfg(test)]
    if LINE_READS_OFF.with(std::cell::Cell::get) {
        return read();
    }
    let kept = LINE_READS.with(|reads| {
        reads
            .borrow_mut()
            .as_mut()
            .and_then(|reads| field(reads).get(line).cloned())
    });
    if let Some(kept) = kept {
        return kept;
    }
    let value = read();
    LINE_READS.with(|reads| {
        if let Some(reads) = reads.borrow_mut().as_mut() {
            field(reads).insert(line.to_owned(), value.clone());
        }
    });
    value
}

/// Count a whole-line reading made for one segment, for the tests.
fn note_segment_line_read() {
    #[cfg(test)]
    SEGMENT_LINE_READS.with(|reads| reads.set(reads.get() + 1));
}

/// [`expand_commands_read`] of `line`, read once per scope.
fn line_expansion(line: &str) -> std::rc::Rc<Expanded> {
    kept_line_read(
        line,
        |reads| &mut reads.expansions,
        || {
            note_segment_line_read();
            std::rc::Rc::new(expand_commands_read(line))
        },
    )
}

/// The argument vector ([`command_argv`]) of each command `line` runs,
/// read once per scope.
fn line_argvs(line: &str) -> std::rc::Rc<[Vec<String>]> {
    kept_line_read(
        line,
        |reads| &mut reads.argvs,
        || {
            note_segment_line_read();
            line_expansion(line)
                .segments
                .iter()
                .map(|segment| command_argv(segment))
                .collect()
        },
    )
}

/// The literals `line` assigns
/// ([`crate::security::unresolved::line_assignments`]), read once per scope.
fn line_assignments(line: &str) -> std::rc::Rc<[(String, String)]> {
    kept_line_read(
        line,
        |reads| &mut reads.assignments,
        || {
            note_segment_line_read();
            crate::security::unresolved::line_assignments(&line_expansion(line).segments).into()
        },
    )
}

/// A command a line runs, as [`own_literal`] matches it: its program name,
/// its arguments and whether the shell passes each one as written.
#[derive(Clone, Debug)]
pub(super) struct LineCommand {
    program: String,
    rest: Vec<String>,
    literal: Vec<bool>,
}

/// The commands `line` runs ([`LineCommand`]), read once per scope.
fn line_commands(line: &str) -> std::rc::Rc<[LineCommand]> {
    kept_line_read(
        line,
        |reads| &mut reads.commands,
        || {
            note_segment_line_read();
            line_expansion(line)
                .segments
                .iter()
                .filter_map(|segment| {
                    let words = shell_words(segment);
                    let literal: Vec<bool> = words.iter().map(ShellWord::literal).collect();
                    let mut tokens: Vec<String> = words.into_iter().map(|word| word.text).collect();
                    strip_reserved_words(&mut tokens);
                    let (name, rest) = strip_launchers(&tokens)?;
                    Some(LineCommand {
                        program: program_name(name).to_string(),
                        rest: rest.to_vec(),
                        literal: literal[literal.len() - rest.len()..].to_vec(),
                    })
                })
                .collect()
        },
    )
}

/// Whether `line` names `RIPGREP_CONFIG_PATH`
/// ([`crate::security::search_pattern::names_ripgrep_config`]), read once
/// per scope.
fn line_names_ripgrep_config(line: &str) -> bool {
    kept_line_read(
        line,
        |reads| &mut reads.ripgrep,
        || {
            #[cfg(test)]
            RIPGREP_LINE_READS.with(|reads| reads.set(reads.get() + 1));
            crate::security::search_pattern::names_ripgrep_config(line)
        },
    )
}

/// The command line an `xargs` or a `find` is judged against, without the
/// search patterns of the command it runs, and the positions of those
/// patterns in `args` (TSK-380): a pattern is text the search matches,
/// never a path the command reads from its input or changes, so it names
/// nothing on the line. GNU `parallel` is not read this way: the commands
/// it builds are judged as segments of their own, which keep the pattern.
fn line_without_patterns(cmd: &str, args: &[String], line: &str) -> (String, Vec<usize>) {
    let patterns = crate::security::search_pattern::pattern_words(
        cmd,
        args,
        &own_literal(line, cmd, args),
        line_names_ripgrep_config(line),
    );
    if patterns.is_empty() {
        return (line.to_string(), patterns);
    }
    let drop: Vec<bool> = (0..args.len()).map(|at| patterns.contains(&at)).collect();
    (line_without_reads(line, cmd, args, &drop), patterns)
}

/// Whether the shell passes each word of `args` as one argument with the
/// text written ([`command_argv_literal`]), read from the one command on
/// `line` that runs `program` with that argument list. When no command, or
/// more than one, has it, no word counts as written.
fn own_literal(line: &str, program: &str, args: &[String]) -> Vec<bool> {
    let commands = line_commands(line);
    let program = program_name(program);
    let mut found = commands
        .iter()
        .filter(|command| command.program == program && command.rest == args);
    match (found.next(), found.next()) {
        (Some(one), None) => one.literal.clone(),
        _ => vec![false; args.len()],
    }
}

/// A ripgrep `--pre` or `--pre-glob` runs a program on every file below
/// each root the call searches, so its roots are judged as a recursive
/// writer's targets (TSK-380 review round 1, P-1): one that holds an
/// enforcement file of a checkout sharing the repository refuses, as does
/// a root the guard cannot resolve, the files an `xargs` or `parallel`
/// takes from its input, and a call whose options it cannot read. With no
/// root it searches the directory it runs in.
fn preprocessor_write_violation(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    use crate::security::search_pattern::{preprocessor, Preprocessor};
    let refuse = |why: String| {
        Some(hook_integrity_violation(
            level,
            format!("`rg --pre` runs a program on every file it searches, and {why}"),
        ))
    };
    let literal = own_literal(line, cmd, args);
    let roots = match preprocessor(cmd, args, &literal, line_names_ripgrep_config(line)) {
        Preprocessor::None => return None,
        Preprocessor::FromInput => {
            return refuse(format!(
                "`{cmd}` gives it the files its input names, which the guard cannot see"
            ))
        }
        Preprocessor::Unread => {
            return refuse("the guard cannot read the options that pick them".to_string())
        }
        Preprocessor::Roots(roots) => roots,
    };
    let targets: Vec<&str> = if roots.is_empty() {
        vec!["."]
    } else {
        roots.iter().map(|at| args[*at].as_str()).collect()
    };
    for target in targets {
        let paths = match resolve_targets(target, cwd, line) {
            Ok(Some(paths)) => paths,
            Ok(None) => {
                return refuse(format!(
                    "it searches `{target}`, which the guard cannot resolve"
                ))
            }
            Err(error) => return refuse(format!("cannot read its roots: {error}")),
        };
        for path in &paths {
            for root in [cwd, payload_cwd] {
                match super::edit_guard::holds_enforcement_files(path, root) {
                    Ok(true) => {
                        return refuse(format!(
                            "it searches `{target}`, which holds enforcement files"
                        ))
                    }
                    Ok(false) => {}
                    Err(error) => return refuse(format!("cannot read its roots: {error}")),
                }
            }
        }
    }
    None
}

/// An `xargs` takes its paths from its input, which the guard cannot see.
/// Its command is judged as written, and one that changes files is refused
/// when the command line names an enforcement path or a worktree folder,
/// as a producer feeding it would (TSK-216 review round 2). With nothing
/// protected in sight it passes: `find build -print0 | xargs -0 rm`.
fn xargs_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    let command = xargs_command(args)?;
    if read_only_program(command) {
        return None;
    }
    let (line, _) = line_without_patterns("xargs", args, line);
    let line = line.as_str();
    if let Some(v) = wrapped_violation(command, level, cwd, payload_cwd, line) {
        return Some(v);
    }
    let named =
        line_names(line, cwd, payload_cwd).or_else(|| worktree_text(line).map(str::to_string))?;
    Some(hook_integrity_violation(
        level,
        format!(
            "`xargs {}` changes the paths it reads from its input, and the command line names `{named}`; name the files on the command line",
            command.join(" ")
        ),
    ))
}

/// A recursive `rm`, or any `chmod`, `chown`, `chgrp` or `chflags`, whose
/// target holds enforcement files changes them from any checkout: `chmod
/// -R 000 .` in a linked worktree reaches its own policy and settings, and
/// `chmod 000 .` makes them unreadable without touching them (TSK-216
/// round 3). A non-recursive `rm` of a checkout root, such as `rm -f .`,
/// reaches nothing below it.
fn recursive_change_violation(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    let recursive = match cmd {
        "rm" => rm_recursive(args),
        "chmod" | "chown" | "chgrp" | "chflags" => true,
        _ => false,
    };
    if !recursive {
        return None;
    }
    for target in rm_operands(args)
        .into_iter()
        .filter(|target| !target.is_empty())
    {
        let paths = match resolve_targets(target, cwd, line) {
            Ok(Some(paths)) => paths,
            Ok(None) => continue,
            Err(error) => {
                return Some(hook_integrity_violation(
                    level,
                    format!("cannot read recursive-change targets: {error}"),
                ))
            }
        };
        for path in &paths {
            for root in [cwd, payload_cwd] {
                match super::edit_guard::holds_enforcement_files(path, root) {
                    Ok(true) => return Some(hook_integrity_violation(level, format!("`{cmd}` would change `{target}`, which holds enforcement files, and what lies below it"))),
                    Ok(false) => {},
                    Err(error) => return Some(hook_integrity_violation(level, format!("cannot read recursive-change targets: {error}"))),
                }
            }
        }
    }
    None
}

/// GNU `parallel` runs a command over its input as `xargs` does; its
/// command is the first word that is not an option, and it is judged as
/// `xargs` judges its command.
fn parallel_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    let start = parallel_template(args).0;
    let command = args.get(start..).filter(|command| !command.is_empty())?;
    if read_only_program(command) {
        return None;
    }
    if let Some(v) = wrapped_violation(command, level, cwd, payload_cwd, line) {
        return Some(v);
    }
    let named =
        line_names(line, cwd, payload_cwd).or_else(|| worktree_text(line).map(str::to_string))?;
    Some(hook_integrity_violation(
        level,
        format!(
            "`parallel {}` changes the paths it reads from its input, and the command line names `{named}`; name the files on the command line",
            command.join(" ")
        ),
    ))
}

/// The deletes of worktrees and the wrapped or scripted writes the text
/// floor judges (TSK-216): `rm -r`, `trash`, `git clean -ff`, `find`,
/// `xargs` and `sed`.
fn wrapper_write_violation(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    if let Some(v) = preprocessor_write_violation(cmd, args, level, cwd, payload_cwd, line) {
        return Some(v);
    }
    let deleted = match cmd {
        "rm" if rm_recursive(args) => Some("`rm -r`"),
        "trash" | "trash-put" => Some("`trash`"),
        _ => None,
    };
    if let Some(what) = deleted {
        if let Some(v) = worktree_delete_check(
            what,
            &rm_operands(args),
            level,
            cwd,
            payload_cwd,
            line,
            None,
        ) {
            return Some(v);
        }
    }
    if cmd == "git" {
        // `git [global options] clean`, as a wrapped or plain command; a
        // top-level git line is also judged through its aliases and
        // retargets in `check_git`.
        if let Some(("clean", rest)) = git_subcommand(args) {
            let mut dir = cwd.to_path_buf();
            let globals = &args[..args.len() - rest.len() - 1];
            for pair in globals.windows(2) {
                if pair[0] == "-C" {
                    dir = integrity_shell_path(&pair[1], &dir);
                }
            }
            if let Some(v) = git_clean_violation(rest, level, &dir, payload_cwd, line) {
                return Some(v);
            }
        }
    }
    if let Some(v) = recursive_change_violation(cmd, args, level, cwd, payload_cwd, line) {
        return Some(v);
    }
    if cmd == "find" {
        if let Some(v) = find_action_violation(args, level, cwd, payload_cwd, line) {
            return Some(v);
        }
    }
    if cmd == "parallel" {
        if let Some(v) = parallel_violation(args, level, cwd, payload_cwd, line) {
            return Some(v);
        }
    }
    if cmd == "xargs" {
        if let Some(v) = xargs_violation(args, level, cwd, payload_cwd, line) {
            return Some(v);
        }
    }
    if cmd == "sed" {
        if let Some(v) = sed_text_violation(args, level, cwd, payload_cwd, line) {
            return Some(v);
        }
    }
    None
}

/// A redirect's literal or expanded target, including a possible protected
/// target whose leaf does not exist yet. Quoted glob characters stay literal.
fn redirect_integrity_path(
    redirects: &Redirects,
    cwd: &Path,
    payload_cwd: &Path,
) -> Option<String> {
    let redirected = redirects
        .targets
        .iter()
        .enumerate()
        .find_map(|(at, target)| {
            if !redirects.patterns.get(at).copied().unwrap_or(true)
                && has_glob(target)
                && !unresolved_word(target)
            {
                return token_integrity_path_literal(target, cwd, payload_cwd);
            }
            token_integrity_path(target, cwd, payload_cwd).or_else(|| {
                if !has_glob(target) {
                    return None;
                }
                // A missing leaf cannot certify a redirect into a protected
                // directory selected by a glob. Keep the prospective spelling
                // protected, including before the hook file exists.
                let path = integrity_shell_path(target, cwd);
                let relative = path.strip_prefix(payload_cwd).ok()?;
                let name = crate::git::GitName::from_os_str(relative.as_os_str());
                let Ok(text) = name.rule_text() else {
                    return Some("cannot inspect the redirect glob's path spelling".into());
                };
                word_could_name(text).map(str::to_owned)
            })
        });
    redirected.or_else(|| {
        redirects
            .unread
            .iter()
            .find_map(|t| token_integrity_path(t, cwd, payload_cwd))
    })
}

/// Block writes that would disarm the enforcement plane. Reads (`cat`, a
/// cp source) keep their separate judgment. A find/xargs child has no redirects.
fn integrity_write_violation(
    tokens: &[String],
    redirects: &Redirects,
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    if let Some(p) = redirect_integrity_path(redirects, cwd, payload_cwd) {
        return Some(hook_integrity_violation(
            level,
            format!("redirect would overwrite the integrity path `{p}`"),
        ));
    }
    // A command whose quoting the redirection reader does not read: any
    // word that could name an enforcement path from some directory may be
    // what it writes (TSK-216 round 12).
    if let Some((word, p)) = redirects
        .unread
        .iter()
        .find_map(|w| word_could_name(w).map(|p| (w, p)))
    {
        return Some(hook_integrity_violation(
            level,
            format!(
                "a redirect on a command with `$'...'` or `$\"...\"` quoting, which the guard does not read, and `{}` could name `{p}`",
                shown_word(word)
            ),
        ));
    }
    let (program, args) = strip_launchers(tokens)?;
    let cmd = crate::security::unresolved::writer_name(program);
    // A launcher's own effects apply to the command it runs: `env -C DIR`
    // moves its directory, and a launcher the guard cannot read with
    // certainty is not dropped silently (TSK-216 round 4).
    let (dirs, uncertain) = launcher_effects(tokens);
    let launched_cwd = dirs.iter().fold(cwd.to_path_buf(), |dir, change| {
        integrity_shell_path(change, &dir)
    });
    let cwd = launched_cwd.as_path();
    // The direct checks 3.0.0 made run first, so a command they refuse keeps
    // their reading, the remote-tracking authority class included, which
    // stays blocked when hook integrity is relaxed. The new hardening only
    // adds refusals after them (TSK-216).
    direct_write_violation(cmd, args, level, cwd, payload_cwd, line)
        .or_else(|| unread_editor_script(cmd, args, level))
        .or_else(|| directory_removal_violation(cmd, args, cwd, level))
        .or_else(|| {
            let why = uncertain.filter(|_| !read_only_program(tokens))?;
            Some(hook_integrity_violation(
                level,
                format!("the guard cannot read the launcher in front of `{cmd}` ({why}), so it cannot tell what that command changes"),
            ))
        })
        .or_else(|| wrapper_write_violation(cmd, args, level, cwd, payload_cwd, line))
        .or_else(|| git_path_writer_violation(cmd, args, level, cwd, payload_cwd, line))
}

/// `args` of a `git` command with the literal values the line assigned
/// before it filled in.
fn filled_git_args(cmd: &str, args: &[String], line: &str) -> Vec<String> {
    filled_words(cmd, args, args, line)
}

/// `words` with the literal values the line assigned before the command
/// `cmd args` filled in.
fn filled_words(cmd: &str, args: &[String], words: &[String], line: &str) -> Vec<String> {
    let mut literals = Literals::default();
    for argv in &*line_argvs(line) {
        if strip_launchers(argv)
            .is_some_and(|(program, rest)| basename(program) == cmd && rest == args)
        {
            break;
        }
        literals.note(argv);
    }
    words.iter().map(|word| literals.fill(word)).collect()
}

/// A Git alias whose expansion `expanded` is a path writer, judged as that
/// command from every directory the op can run in (issue 633, review PW-1).
/// `args` is the op as written, which the line's assignments precede.
fn alias_path_writer_violation(
    args: &[String],
    expanded: &[String],
    moved: &Moves<'_>,
    level: PolicyLevel,
    line: &str,
    cwd: &Path,
) -> Option<Violation> {
    if !level.is_active() {
        return None;
    }
    let filled = filled_words("git", args, expanded, line);
    let (verb, rest) = git_subcommand(&filled)?;
    match &moved.cwd {
        Cwd::Paths(dirs) => dirs.iter().find_map(|dir| {
            path_writers::violation(verb, &filled, rest, level, (&cwd.join(dir), cwd), line)
        }),
        Cwd::Unknown(why) => path_writers::unknown_directory(verb, rest, level, why),
    }
}

/// A Git command that writes work-tree files without moving HEAD, judged by
/// the content it would put on an enforcement path, read from the object
/// store (issue 633). It runs after the other writer checks, so a command
/// they refuse keeps their reading.
fn git_path_writer_violation(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    if cmd != "git" || !level.is_active() {
        return None;
    }
    let filled = filled_git_args(cmd, args, line);
    let (verb, rest) = git_subcommand(&filled)?;
    path_writers::violation(verb, &filled, rest, level, (cwd, payload_cwd), line)
}

pub(crate) fn git_command_write_violation(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    if let Some(finding) = xargs_git_write(cmd, args, level) {
        return Some(finding);
    }
    if !level.is_active() {
        return None;
    }
    if cmd == "git" {
        let filled = filled_git_args(cmd, args, line);
        if let Some((verb, rest)) = git_subcommand(&filled) {
            if verb == "config" {
                if let Some(finding) = checkout_config_write(rest, level) {
                    return Some(finding);
                }
                if config_writes_hooks_path(rest) {
                    return Some(hook_integrity_violation(level,
                        "`git config` would write core.hooksPath, which changes where git looks for hooks".into()));
                }
            }
            if let Some(finding) =
                git_output_violation(verb, &filled, rest, level, cwd, payload_cwd)
            {
                return Some(finding);
            }
            let creates = matches!(verb, "clone" | "init")
                || (verb == "worktree" && rest.first().is_some_and(|word| word == "add"));
            if creates {
                let mut directory = cwd.to_path_buf();
                let globals = &filled[..filled.len() - rest.len() - 1];
                for pair in globals.windows(2) {
                    if pair[0] == "-C" {
                        directory = directory.join(&pair[1]);
                    }
                }
                let cwd = directory.as_path();
                if filled.iter().any(|word| expands(word)) {
                    return Some(hook_integrity_violation(level,
                        format!("cannot prove the `git {verb}` creation target; pass a literal path outside enforcement directories")));
                }
                // All explicit path operands are judged. Option values may
                // also be paths that Git uses while creating the checkout.
                if let Some(path) = arg_integrity_path(rest, cwd, payload_cwd) {
                    return Some(hook_integrity_violation(
                        level,
                        format!("`git {verb}` would create inside `{path}`"),
                    ));
                }
                let operands: Vec<String> = if verb == "init" {
                    git_init_paths(rest)
                } else {
                    rest.to_vec()
                };
                for word in operands.iter().filter(|word| !word.starts_with('-')) {
                    let path = integrity_shell_path(word, cwd);
                    if let Some(finding) = creation_path_violation(verb, &path, level, payload_cwd)
                    {
                        return Some(finding);
                    }
                }
            }
        }
    }
    None
}

/// A Git output path that lands on or inside an enforcement path, judged
/// as the creation targets of clone, init and worktree add are.
fn git_output_violation(
    verb: &str,
    filled: &[String],
    rest: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
) -> Option<Violation> {
    let outputs = match runners::output_paths(verb, rest) {
        Ok(outputs) if outputs.is_empty() => return None,
        Ok(outputs) => outputs,
        Err(why) => return Some(hook_integrity_violation(level, why)),
    };
    let mut directory = cwd.to_path_buf();
    let globals = &filled[..filled.len() - rest.len() - 1];
    for pair in globals.windows(2) {
        if pair[0] == "-C" {
            directory = integrity_shell_path(&pair[1], &directory);
        }
    }
    let cwd = directory.as_path();
    for output in &outputs {
        if expands(output) || output.is_empty() {
            return Some(hook_integrity_violation(
                level,
                format!("cannot prove the `git {verb}` output path; pass a literal path outside enforcement directories"),
            ));
        }
        // A repository's own configuration file, and a user or system one,
        // is judged by the key checks of `git config`; any other file is an
        // output.
        if verb == "config" {
            let path = integrity_shell_path(output, cwd);
            if git_configuration_file(&path)
                || super::edit_guard::global_git_config_target(&path, payload_cwd)
            {
                continue;
            }
        }
        if let Some(path) = token_integrity_path(output, cwd, payload_cwd) {
            return Some(hook_integrity_violation(
                level,
                format!("`git {verb}` would write the integrity path `{path}`"),
            ));
        }
        if verb != "config" {
            let path = integrity_shell_path(output, cwd);
            if let Some(finding) = creation_path_violation(verb, &path, level, payload_cwd) {
                return Some(finding);
            }
        }
    }
    None
}

/// `config` or `config.worktree` in a Git directory: under a `.git`
/// component, or in a bare or separate directory holding HEAD.
fn git_configuration_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == "config" || name == "config.worktree")
        && path.parent().is_some_and(|dir| {
            // A checkout's `.git`, or a bare or separate Git directory,
            // which holds HEAD.
            dir.components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
                || crate::absence::cannot_exist(&dir.join("HEAD")).is_ok_and(|absent| !absent)
        })
}

fn creation_path_violation(
    verb: &str,
    path: &Path,
    level: PolicyLevel,
    payload_cwd: &Path,
) -> Option<Violation> {
    for resolve in [false, true] {
        let path = match super::edit_guard::normalized(path, resolve) {
            Ok(path) => path,
            Err(error) => return Some(hook_integrity_violation(level, error.to_string())),
        };
        if let Some(finding) = owned_creation_path_violation(verb, &path, level, payload_cwd) {
            return Some(finding);
        }
    }
    None
}

fn owned_creation_path_violation(
    verb: &str,
    path: &Path,
    level: PolicyLevel,
    payload_cwd: &Path,
) -> Option<Violation> {
    let owners = match super::repo::target_roots(path, payload_cwd) {
        Ok(owners) => owners,
        Err(error) => return Some(hook_integrity_violation(level, error)),
    };
    for owner in owners {
        if verb == "init" {
            match super::repo::configured_worktree_target(path, &owner) {
                Ok(true) => {
                    return Some(hook_integrity_violation(
                        level,
                        format!(
                            "`git init` would create inside configured worktree location `{}`",
                            path.display()
                        ),
                    ))
                }
                Err(error) => return Some(hook_integrity_violation(level, error)),
                Ok(false) => {}
            }
        }
        let Ok(Some(repo)) = super::repo::open(&owner) else {
            continue;
        };
        let roots = match super::edit_guard::checkout_roots(&repo) {
            Ok(roots) => roots,
            Err(error) => return Some(hook_integrity_violation(level, error)),
        };
        for root in roots {
            let Ok(relative) = path.strip_prefix(&root) else {
                continue;
            };
            if relative.components().next().is_some_and(|first| {
                [
                    ".git",
                    ".claude",
                    ".codeflow",
                    ".codex",
                    ".grok",
                    ".agents",
                    ".github",
                ]
                .iter()
                .any(|name| first.as_os_str().eq_ignore_ascii_case(name))
            }) {
                return Some(hook_integrity_violation(
                    level,
                    format!(
                        "`git {verb}` would create inside enforcement directory `{}`",
                        path.display()
                    ),
                ));
            }
        }
    }
    None
}

/// Both init's checkout and separate Git directory are creation targets.
fn git_init_paths(args: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    let mut checkout = false;
    let mut words = args.iter();
    let mut options = true;
    while let Some(word) = words.next() {
        if options && word == "--" {
            options = false;
            continue;
        }
        if options {
            if word == "--separate-git-dir" {
                if let Some(path) = words.next() {
                    paths.push(path.clone());
                }
                continue;
            }
            if let Some(path) = word.strip_prefix("--separate-git-dir=") {
                paths.push(path.to_string());
                continue;
            }
            if matches!(
                word.as_str(),
                "--template" | "--initial-branch" | "-b" | "--object-format" | "--ref-format"
            ) {
                words.next();
                continue;
            }
            if word.starts_with('-') {
                continue;
            }
        }
        paths.push(word.clone());
        checkout = true;
    }
    if !checkout {
        paths.push(".".to_string());
    }
    paths
}

/// Programs whose `-o` is a flag or takes a value that is not a file the
/// program writes (`ls -o`, `find -o`, `grep -o`, `unzip -o`, `set -o`).
const FLAG_O_PROGRAMS: &[&str] = &[
    "ag", "bash", "cut", "df", "du", "egrep", "fgrep", "find", "git", "grep", "join", "ls", "lsof",
    "mount", "pgrep", "pkill", "ps", "rg", "sed", "set", "sh", "ssh", "tar", "test", "unzip",
    "xargs", "zsh", "[",
];

/// The files a program writes through an output option or in place, which
/// the writer table does not list (TSK-1002 Fable review 15): the value of
/// `-o`, `--output`, `--outfile`, `--output-file` or `-out` for any
/// program whose `-o` is not a flag ([`FLAG_O_PROGRAMS`]); the operands of
/// an in-place editor (`awk -i inplace`, `sponge`, `dos2unix` and its
/// siblings, `sd`, `yq -i`, `ruby -i`) or a compressor that replaces its
/// operand (`gzip`, `xz`, `zstd --rm` and the like, unless `-c`, `-k`,
/// `-t` or `-l`); the output operand of `uniq IN OUT` and `xxd IN OUT`;
/// and the prefix `split` or `csplit` writes its pieces under. `None` when
/// the program writes none of these.
#[allow(clippy::too_many_lines)] // One reading per writer family, each from its own manual.
fn output_writer_paths(cmd: &str, args: &[String]) -> Option<Vec<String>> {
    let mut paths = Vec::new();
    let mut words = args.iter().peekable();
    while let Some(word) = words.next() {
        let separate = matches!(
            word.as_str(),
            "--output" | "--outfile" | "--output-file" | "--out-file" | "-out"
        ) || word == "-o" && !FLAG_O_PROGRAMS.contains(&cmd);
        if separate {
            paths.extend(words.next().cloned());
            continue;
        }
        if let Some((option, value)) = word.split_once('=') {
            if matches!(
                option,
                "--output" | "--outfile" | "--output-file" | "--out-file" | "-out"
            ) {
                paths.push(value.to_string());
            }
        } else if let Some(value) = word.strip_prefix("-o").filter(|value| {
            !value.is_empty() && matches!(cmd, "sort" | "shuf" | "iconv" | "gsort" | "gshuf")
        }) {
            paths.push(value.to_string());
        }
    }
    let operands = || -> Vec<String> {
        args.iter()
            .filter(|word| !word.starts_with('-') || word.as_str() == "-")
            .cloned()
            .collect()
    };
    let has = |flags: &[&str]| args.iter().any(|word| flags.contains(&word.as_str()));
    match cmd {
        "awk" | "gawk"
            if args
                .windows(2)
                .any(|pair| pair[0] == "-i" && pair[1].starts_with("inplace"))
                || args.iter().any(|word| {
                    word.starts_with("-iinplace") || word.starts_with("--include=inplace")
                }) =>
        {
            paths.extend(operands());
        }
        "sponge" | "dos2unix" | "unix2dos" | "mac2unix" | "unix2mac" | "sd" => {
            paths.extend(operands());
        }
        "yq" if has(&["-i", "--inplace"]) => paths.extend(operands()),
        "ruby" if args.iter().any(|word| word.starts_with("-i")) => paths.extend(operands()),
        "gzip" | "gunzip" | "bzip2" | "bunzip2" | "xz" | "unxz" | "lzma" | "unlzma" | "lz4"
        | "compress" | "uncompress" | "zstd" | "unzstd"
            if !has(&[
                "-c",
                "--stdout",
                "--to-stdout",
                "-k",
                "--keep",
                "-t",
                "--test",
                "-l",
                "--list",
            ]) && (!matches!(cmd, "zstd" | "unzstd") || has(&["--rm"])) =>
        {
            paths.extend(operands());
        }
        "uniq" | "xxd" => paths.extend(operands().into_iter().nth(1)),
        "split" | "gsplit" => {
            let valued = [
                "-b",
                "-l",
                "-n",
                "-a",
                "-C",
                "-t",
                "--additional-suffix",
                "--filter",
            ];
            let mut rest = Vec::new();
            let mut words = args.iter();
            while let Some(word) = words.next() {
                if valued.contains(&word.as_str()) {
                    words.next();
                } else if !word.starts_with('-') || word == "-" {
                    rest.push(word.clone());
                }
            }
            if let Some(prefix) = rest.get(1) {
                paths.push(format!("{prefix}aa"));
                paths.push(prefix.clone());
            }
        }
        "csplit" | "gcsplit" => {
            let mut words = args.iter();
            while let Some(word) = words.next() {
                let prefix = match word.as_str() {
                    "-f" | "--prefix" => words.next().cloned(),
                    _ => word.strip_prefix("--prefix=").map(str::to_string),
                };
                if let Some(prefix) = prefix {
                    paths.push(format!("{prefix}00"));
                    paths.push(prefix);
                }
            }
        }
        _ => {}
    }
    (!paths.is_empty()).then_some(paths)
}

/// The writes 3.0.0 judged directly: a mutating command's own path
/// arguments, `dd of=`, `sed -i` files and script writes, the destination
/// of `cp`, `ln` and `rsync`, and `git rm` or `git mv`.
fn direct_write_violation(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    // Config is judged after shell-state tracking with its actual argv. Raw
    // integrity tokens still contain redirects and must not become values.
    if !(cmd == "git" && git_subcommand(args).is_some_and(|(verb, _)| verb == "config")) {
        if let Some(finding) = git_command_write_violation(cmd, args, level, cwd, payload_cwd, line)
        {
            return Some(finding);
        }
    } else if level.is_active() {
        // The file a config write changes is an output like any other; its
        // keys are judged after shell-state tracking (TSK-379 round 9).
        if let Some(finding) = git_subcommand(args).and_then(|(verb, rest)| {
            git_output_violation(verb, args, rest, level, cwd, payload_cwd)
        }) {
            return Some(finding);
        }
    }
    let write_args = match cmd {
        "find" => find_mutating_roots(args),
        "rm" | "unlink" | "mv" | "tee" | "truncate" | "shred" | "chmod" | "chown" | "mkdir"
        | "touch" | "ed" | "ex" | "vi" | "vim" | "nvim" | "view" | "rview" | "rvim" => Some(args),
        _ => None,
    };
    // Every writer the table lists goes through the one judge exec-guard
    // uses too: what it copies, the files its options and operands write
    // (from the line's option environment as well), an option the table
    // does not list, and where it places files (review round 23).
    let guard = GitWriter {
        cmd,
        level,
        cwd,
        payload_cwd,
        line,
    };
    let assigned = line_assignments(line);
    if let Some(v) = crate::security::unresolved::judge_writer(cmd, args, &assigned, &guard) {
        return Some(v);
    }
    if let Some(p) = write_args.and_then(|paths| {
        if paths.is_empty() && cmd == "find" {
            token_integrity_path(".", cwd, payload_cwd)
        } else {
            arg_integrity_path(paths, cwd, payload_cwd)
                .or_else(|| unresolved_names_enforcement(paths, line, cwd, payload_cwd))
        }
    }) {
        return Some(hook_integrity_violation(
            level,
            format!("`{cmd}` targets the integrity path `{p}`"),
        ));
    }
    if let Some(p) = output_writer_paths(cmd, args)
        .and_then(|paths| arg_integrity_path(&paths, cwd, payload_cwd))
    {
        return Some(hook_integrity_violation(
            level,
            format!("`{cmd}` writes the integrity path `{p}`"),
        ));
    }
    if cmd == "dd" {
        if let Some(p) = args
            .iter()
            .filter_map(|arg| arg.strip_prefix("of="))
            .find_map(|path| token_integrity_path(path, cwd, payload_cwd))
        {
            return Some(hook_integrity_violation(
                level,
                format!("`dd` writes the integrity path `{p}`"),
            ));
        }
    }
    if cmd == "sed" {
        if let Some(v) = sed_integrity_violation(args, level, cwd, payload_cwd, line) {
            return Some(v);
        }
    }
    if cmd == "git" && matches!(args.first().map(String::as_str), Some("rm" | "mv")) {
        if let Some(p) = arg_integrity_path(&args[1..], cwd, payload_cwd) {
            return Some(hook_integrity_violation(
                level,
                format!("`git {}` removes the integrity path `{p}`", args[0]),
            ));
        }
    }
    None
}

fn sed_integrity_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
    line: &str,
) -> Option<Violation> {
    if requests_in_place(args) {
        let words = sed_args_words(line, args);
        if let Some(p) = sed_file_operand_indices(args).into_iter().find_map(|at| {
            let file = args[at].as_str();
            let literal = words
                .as_ref()
                .and_then(|words| words.get(at))
                .is_some_and(|w| !w.pattern && !w.fills());
            if literal {
                token_integrity_path_literal(file, cwd, payload_cwd)
            } else {
                token_integrity_path(file, cwd, payload_cwd)
            }
        }) {
            return Some(hook_integrity_violation(
                level,
                format!("`sed -i` edits the integrity path `{p}`"),
            ));
        }
    }
    match sed_script_writes(args, cwd) {
        SedRead::Read(paths) => {
            if let Some((path, p)) = paths
                .iter()
                .find_map(|path| token_integrity_path(path, cwd, payload_cwd).map(|p| (path, p)))
            {
                // Name what runs: a word of a command that `e` or the
                // `e` flag of `s` runs, or a file a `w` command, the
                // `w` flag or an in-place backup writes.
                let runs = match sed_script_split(args, Some(cwd)) {
                    SedRead::Read((writes, run, _)) => run.contains(path) && !writes.contains(path),
                    SedRead::Unreadable { .. } => false,
                };
                let what = if runs {
                    "a command a `sed` script runs (`e` or the `e` flag of `s`) can write"
                } else {
                    "a `sed` script `w` command or backup writes"
                };
                return Some(hook_integrity_violation(
                    level,
                    format!("{what} the integrity path `{p}`"),
                ));
            }
        }
        SedRead::Unreadable { file, why } => {
            return Some(hook_integrity_violation(
                level,
                format!("cannot read `sed` script `{file}`: {why}"),
            ))
        }
    }
    if let Some(v) = sed_file_command_violation(args, level, cwd, payload_cwd) {
        return Some(v);
    }
    None
}

/// Git-guard's side of the shared writer judge: the integrity files and
/// prefixes, and the repository git configuration a copy can replace
/// (review round 23).
struct GitWriter<'a> {
    cmd: &'a str,
    level: PolicyLevel,
    cwd: &'a Path,
    payload_cwd: &'a Path,
    line: &'a str,
}

impl GitWriter<'_> {
    /// The integrity path one of `paths` names, as spelled or unresolved
    /// on a line that names an enforcement path.
    fn integrity(&self, paths: &[String]) -> Option<String> {
        arg_integrity_path(paths, self.cwd, self.payload_cwd)
            .or_else(|| unresolved_names_enforcement(paths, self.line, self.cwd, self.payload_cwd))
    }

    fn refuse(&self, message: String) -> Violation {
        hook_integrity_violation(self.level, message)
    }
}

impl crate::security::unresolved::WriterGuard for GitWriter<'_> {
    type Found = Violation;

    fn writes(&self, path: &str) -> Option<Violation> {
        let p = self.integrity(&[path.to_string()])?;
        Some(self.refuse(format!("`{}` writes the integrity path `{p}`", self.cmd)))
    }

    fn copies(&self, copy: &crate::security::unresolved::CopyRead) -> Option<Violation> {
        let cmd = self.cmd;
        // rsync reads an empty operand as the current directory, so a
        // source or destination spelled `''` is judged as `.`; mv follows
        // the same reading (TSK-379 security round 8).
        let current = |path: &String| {
            if path.is_empty() {
                ".".to_string()
            } else {
                path.clone()
            }
        };
        let copy = &crate::security::unresolved::CopyRead {
            dest: copy.dest.as_ref().map(current),
            target: copy.target,
            sources: copy.sources.iter().map(current).collect(),
            directories: copy.directories,
            written: copy.written.clone(),
            flags: copy.flags.clone(),
            unknown: copy.unknown.clone(),
        };
        // A dry run writes nothing at its destination.
        if cmd == "rsync" && copy.flags.iter().any(|f| f == "-n" || f == "--dry-run") {
            return None;
        }
        if cmd == "mv"
            || (cmd == "rsync" && copy.flags.iter().any(|flag| rsync_removes_source(flag)))
        {
            if let Some(finding) = copy
                .sources
                .iter()
                .find_map(|source| contained_git_directory_violation(source, self.cwd, self.level))
            {
                return Some(finding);
            }
            if let Some(path) = self.integrity(&copy.sources) {
                return Some(self.refuse(format!("`{cmd}` removes the integrity source `{path}`")));
            }
            let sources: Vec<_> = copy.sources.iter().map(String::as_str).collect();
            if let Some(finding) = worktree_delete_check(
                &format!("`{cmd}` removes its source"),
                &sources,
                self.level,
                self.cwd,
                self.payload_cwd,
                self.line,
                None,
            ) {
                return Some(finding);
            }
        }
        if let Some(p) = self.integrity(&copy_destinations(cmd, copy)) {
            return Some(self.refuse(format!("`{cmd}` writes the integrity path `{p}`")));
        }
        if cmd == "rsync" && copy.flags.iter().any(|flag| flag.starts_with("--delete")) {
            if let Some(finding) = copy
                .dest
                .iter()
                .find_map(|dest| contained_git_directory_violation(dest, self.cwd, self.level))
            {
                return Some(finding);
            }
            // Deleting what the source lacks empties a checkout destination
            // as a recursive removal does (TSK-379 security round 8).
            let dests: Vec<_> = copy.dest.iter().map(String::as_str).collect();
            if let Some(finding) = worktree_delete_check(
                &format!("`{cmd} --delete` removes from its destination"),
                &dests,
                self.level,
                self.cwd,
                self.payload_cwd,
                self.line,
                None,
            ) {
                return Some(finding);
            }
        }
        let p = git_config_destination(cmd, copy, self.cwd)?;
        Some(self.refuse(format!(
            "`{cmd}` would put a file in place of the git configuration `{p}`, and a symbolic link there sends later `git config` writes to the file it points at"
        )))
    }

    fn unread(
        &self,
        option: &str,
        effects: &crate::security::unresolved::WriterEffects,
    ) -> Option<Violation> {
        let words: Vec<String> = effects
            .read
            .operands
            .iter()
            .chain(effects.copy.iter().flat_map(|c| c.dest.iter()))
            .chain(effects.read.values.iter().map(|(_, value)| value))
            .cloned()
            .collect();
        let p = self.integrity(&words)?;
        Some(self.refuse(format!(
            "`{}` is given `{option}`, an option the guard does not read, so any of its words could be a target, and one names the integrity path `{p}`",
            self.cmd
        )))
    }

    fn places(
        &self,
        places: &crate::security::unresolved::Places,
        effects: &crate::security::unresolved::WriterEffects,
    ) -> Option<Violation> {
        use crate::security::unresolved::DirOrder;
        let join = |base: &str, dir: &str| {
            if dir.starts_with(['/', '~', '$']) {
                dir.to_string()
            } else {
                format!("{}/{dir}", base.trim_end_matches('/'))
            }
        };
        let dirs: Vec<String> = match places.order {
            DirOrder::Sequential => places
                .dirs
                .iter()
                .fold(Vec::<String>::new(), |mut at, dir| {
                    let next = at
                        .last()
                        .map_or_else(|| dir.clone(), |last| join(last, dir));
                    at.push(next);
                    at
                })
                .into_iter()
                .last()
                .into_iter()
                .collect(),
            DirOrder::Last => places.dirs.last().cloned().into_iter().collect(),
            DirOrder::Each => {
                let dest = effects.copy.as_ref().and_then(|c| c.dest.as_deref());
                places
                    .dirs
                    .iter()
                    .flat_map(|dir| {
                        std::iter::once(dir.clone()).chain(dest.map(|dest| join(dest, dir)))
                    })
                    .collect()
            }
        };
        let p = self.integrity(&dirs)?;
        Some(self.refuse(format!(
            "`{}` places files it does not name in the integrity path `{p}`",
            self.cmd
        )))
    }
}

fn directory_removal_violation(
    cmd: &str,
    args: &[String],
    cwd: &Path,
    level: PolicyLevel,
) -> Option<Violation> {
    let removed = match cmd {
        "rm" | "rmdir" => Some(args),
        "find" => find_mutating_roots(args),
        _ => None,
    }?;
    // An empty filename names nothing for these programs: rm, rmdir and
    // find each report it missing and remove nothing.
    removed
        .iter()
        .filter(|path| !path.is_empty() && !path.starts_with('-'))
        .find_map(|path| contained_git_directory_violation(path, cwd, level))
}

fn contained_git_directory_violation(
    path: &str,
    cwd: &Path,
    level: PolicyLevel,
) -> Option<Violation> {
    let target = integrity_shell_path(path, cwd);
    match super::repo::contains_git_directory(&target) {
        Ok(false) => None,
        Ok(true) => Some(hook_integrity_violation(
            level,
            format!(
                "removal target `{}` contains a Git directory and its enforcement files",
                target.display()
            ),
        )),
        Err(error) => Some(hook_integrity_violation(level, error)),
    }
}

/// The paths a copy, link, move or install call writes, read with the
/// writer table's arity by the shared judge
/// ([`crate::security::unresolved::judge_writer`]): the
/// files its options write; with `install -d` every operand (each is a
/// directory it makes); with `-t DIR` each source's name in `DIR`;
/// otherwise the destination, and for `install` each source's name inside
/// it in case it is a directory. With an option the table does not list,
/// whose arity is unknown, every operand could be the destination and
/// each is returned.
fn copy_destinations(cmd: &str, read: &crate::security::unresolved::CopyRead) -> Vec<String> {
    let inside = |dir: &str, source: &str| {
        let base = source
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(source);
        format!("{}/{base}", dir.trim_end_matches('/'))
    };
    let mut paths = read.written.clone();
    if read.directories || read.unknown.is_some() {
        paths.extend(read.sources.iter().cloned());
        paths.extend(read.dest.iter().cloned());
        if read.directories {
            return paths;
        }
    }
    if let Some(dest) = &read.dest {
        if !read.target {
            paths.push(dest.clone());
        }
        // A copy into a target directory lands each source there; `install`
        // is also judged at each source's name inside its destination, in
        // case that is a directory (review round 19). For `cp`, `ln` and
        // `rsync` the destination directory itself is judged.
        if read.target || cmd == "install" {
            paths.extend(read.sources.iter().map(|source| inside(dest, source)));
        }
    }
    paths
}

/// The git configuration a link, copy or move puts a file in place of: its
/// destination, or each entry it makes in a destination directory, when that
/// is the `config` or `config.worktree` of a git directory, such as a
/// submodule's under `modules` or a bare git directory's. git follows a
/// symbolic link there, so a link made on the same line as a `git config`
/// write would send that write to the user's file before the guard can read
/// the link (review round twelve).
fn git_config_destination(
    cmd: &str,
    read: &crate::security::unresolved::CopyRead,
    cwd: &Path,
) -> Option<String> {
    if !matches!(
        cmd,
        "ln" | "cp" | "mv" | "rsync" | "scp" | "ditto" | "install"
    ) {
        return None;
    }
    let mut destinations: Vec<PathBuf> = match (&read.dest, read.target) {
        (Some(dir), true) => {
            let dir = integrity_shell_path(dir, cwd);
            read.sources.iter().map(|op| entry_in(&dir, op)).collect()
        }
        (Some(dest), false) => {
            let path = integrity_shell_path(dest, cwd);
            let entries = || read.sources.iter().map(|op| entry_in(&path, op));
            if dest.ends_with('/') {
                entries().collect()
            } else {
                match crate::absence::is_kind(&path, true) {
                    Some(true) => entries().collect(),
                    Some(false) => vec![path.clone()],
                    // Kept strict: a destination whose type cannot be read
                    // is judged as the file and as a directory.
                    None => entries().chain([path.clone()]).collect(),
                }
            }
        }
        (None, _) if cmd == "ln" && read.sources.len() == 1 => {
            vec![entry_in(cwd, &read.sources[0])]
        }
        (None, _) => Vec::new(),
    };
    // With an option the table does not list, any operand could be the
    // destination.
    if read.unknown.is_some() {
        destinations.extend(
            read.sources
                .iter()
                .chain(&read.dest)
                .map(|op| integrity_shell_path(op, cwd)),
        );
    }
    destinations.into_iter().find_map(|path| {
        // OS text rule (issue 79): a name that is not text is neither
        // `config` nor `config.worktree`, as its bytes are not. A git
        // directory the guard cannot read may be one, so it refuses.
        let config = |p: &Path| {
            p.file_name()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|name| {
                    matches!(name.to_lowercase().as_str(), "config" | "config.worktree")
                })
                && repository_config_file(p, true) != Some(false)
        };
        (config(&path) || real(&path).as_deref().is_some_and(config))
            .then(|| path.display().to_string())
    })
}

/// The entry a link, copy or move of `source` makes in the directory `dir`.
fn entry_in(dir: &Path, source: &str) -> PathBuf {
    let name = source
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(source);
    dir.join(name)
}

// ---------------------------------------------------------------------------
// command expansion (task: TOKEN DETECTION HARDENING — wrapper evasions)
// ---------------------------------------------------------------------------

/// Expand a raw command into candidate simple-command strings, unwrapping the
/// shell constructs an agent can hide a `git`/`gh` token behind so it is not
/// only the first word of a `&&`/`||`/`;`/`|` segment that is inspected:
/// newlines, backgrounding `&`, subshells `( )`, brace groups `{ }`,
/// `$(…)`/backtick command substitution, `bash -c '…'`, `eval '…'` and `env
/// -S '…'`, each body unwrapped again in turn up to [`NESTING_LIMIT`]. Text
/// the shell never executes stays out: comments and heredoc bodies (see
/// [`split_into_segments`]). Program
/// resolution goes through [`strip_launchers`], so an env/`command` prefix on
/// the wrapper (`env FOO=1 bash -c …`) and a clustered short flag (`bash -lc`)
/// are both handled. A floor-raise, not a solve — arbitrary interpreters
/// (`python3 -c`) and pipe-to-shell (`echo … | sh`) are the genuinely unbounded
/// tail and stay a documented residual (ADR-0009), backstopped by CI + remote.
pub(crate) fn expand_commands(command: &str) -> Vec<String> {
    expand_commands_read(command).segments
}

/// What [`expand_commands_read`] reads from a line.
#[derive(Debug, Default)]
pub(crate) struct Expanded {
    /// The simple commands the line runs ([`expand_commands`]).
    pub(crate) segments: Vec<String>,
    /// Each command word whose expansion the guard cannot fill in (`$CMD`
    /// with no literal assigned before it, `${X:-y}`, a substitution), in
    /// the order the line runs them. The closed rule of TSK-242 refuses one
    /// on a line that names a protected target.
    pub(crate) unread_commands: Vec<String>,
    /// Which segments are other readings of a command (TSK-1456).
    pub(crate) readings: Vec<Reading>,
}

/// The segments in `within` are other readings of the command at index
/// `of` ([`Expanded::segments`]): each runs in its place, not beside it.
#[derive(Debug)]
pub(crate) struct Reading {
    pub(crate) within: std::ops::Range<usize>,
    pub(crate) of: usize,
    /// The program word the guard could not fill in, when these are its
    /// readings ([`unread_program_readings`]).
    pub(crate) unread: Option<String>,
}

/// The program words the guard could not fill in that the segment at
/// `index` is a reading of, outermost first (TSK-1456).
pub(crate) fn unread_words(readings: &[Reading], index: usize) -> Vec<String> {
    let mut words: Vec<(usize, &str)> = readings
        .iter()
        .filter(|reading| reading.within.contains(&index))
        .filter_map(|reading| Some((reading.within.start, reading.unread.as_deref()?)))
        .collect();
    words.sort_unstable();
    words.dedup_by(|a, b| a.1 == b.1);
    words
        .into_iter()
        .map(|(_, word)| word.to_string())
        .collect()
}

/// The way through for a refusal of a reading of program words the guard
/// cannot fill in ([`unread_words`]), appended to the refusal's message.
/// Empty when there are none.
pub(crate) fn unread_program_hint(words: &[String]) -> String {
    if words.is_empty() {
        return String::new();
    }
    let shown = words
        .iter()
        .map(|word| format!("`{}`", shown_word(word)))
        .collect::<Vec<_>>()
        .join(" and ");
    format!(
        ". The shell fills in {shown} in the program position only when the command runs, \
         so the guard judged the command under the programs it guards and refused this \
         one. Write the program name literally in place of {shown}"
    )
}

/// [`expand_commands`], with the command words it could not fill in. A
/// shell `-c` body, an `eval` body or a command word that expands a name
/// the line assigned a literal before it is read with that literal
/// (`CMD='git config ...'; sh -c "$CMD"`, TSK-242 review round 15).
pub(crate) fn expand_commands_read(command: &str) -> Expanded {
    expand_command_bodies(command, true)
}

fn expand_shell_commands(command: &str) -> Expanded {
    expand_command_bodies(command, false)
}

fn expand_command_bodies(command: &str, git_bodies: bool) -> Expanded {
    let raw = command_segments(command);
    let mut out = Expanded::default();
    expand_segments(raw, &mut out, 1, &mut Literals::default(), git_bodies);
    out
}

/// Split shell syntax without also expanding the code carried by a command.
/// Position-aware consumers already visit those bodies with their own state.
pub(crate) fn command_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    split_into_segments(command, &mut segments, 0, false);
    segments
}

/// Push each segment, then the commands its text carries, unwrapped again
/// in turn: a `bash -c` body inside another, an `eval` of one, or an `env
/// -S` string, with the literals assigned before it filled in, and a
/// command word that expands such a literal read as the words it becomes.
/// Each body level counts toward [`NESTING_LIMIT`]; a body past it is the
/// [`NESTING_UNREAD`] marker, which refuses the line (TSK-242 review round
/// 14).
fn expand_segments(
    segments: Vec<String>,
    out: &mut Expanded,
    depth: usize,
    literals: &mut Literals,
    git_bodies: bool,
) {
    for seg in segments {
        // Each word as written too, for the readings below (TSK-1456).
        let (mut toks, mut marks) = command_argv_marked(&seg);
        let written = toks.len();
        strip_reserved_words(&mut toks);
        marks.drain(..written - toks.len());
        let carries_git = strip_launchers(&toks)
            .is_some_and(|(program, args)| runners::arguments(program, args).is_some());
        let carried = if !git_bodies && carries_git {
            Vec::new()
        } else {
            carried_commands(&toks)
        };
        let mut bodies: Vec<String> = carried.iter().map(|body| literals.fill(body)).collect();
        bodies.extend(crate::security::composed::paths::literal_input_script(&seg));
        let words = toks;
        let mut unreadable = false;
        // Other readings of this command (TSK-1456): each runs in its place,
        // not after it.
        let mut alternatives: Vec<String> = Vec::new();
        let mut unread = None;
        if let Some((at, taker)) = launched_at_written(&words, Some(&marks)) {
            let program = words[at].as_str();
            let marked = marks[at].as_str();
            let placed = leading_word_written(marked, taker);
            // A program word the guard cannot fill in is judged under the
            // programs the guards protect (TSK-1456 AC-9).
            let mut read_unread = |alternatives: &mut Vec<String>| {
                match unread_program_readings(&marks, at) {
                    Some(readings) => alternatives.extend(readings),
                    None => unreadable = true,
                }
                unread = Some(program.to_string());
            };
            if expands(program) {
                if literals.resolves(program) {
                    bodies.push(literals.fill_words(&words));
                } else {
                    out.unread_commands.push(program.to_string());
                    // A substitution keeps git-guard's own refusal, and a
                    // `$` a quote made literal fills in nothing.
                    if !program.contains(['`', '\u{1}', '\u{2}']) && expands_marked(marked) {
                        read_unread(&mut alternatives);
                    }
                }
            } else {
                // A word `env` reads as an assignment may still be one zsh
                // rewrites first (`env =name`), so its readings stand too.
                let unplaced = placed == LeadingWord::Unplaced;
                match program_readings(&marks, at) {
                    Some(readings) if !readings.is_empty() => alternatives.extend(readings),
                    Some(_) if !unplaced && unread_pattern(marked) => {
                        read_unread(&mut alternatives);
                    }
                    Some(_) => {}
                    None => unreadable = true,
                }
            }
            if placed == LeadingWord::Unplaced {
                let (readings, incomplete) = other_readings(&marks, at);
                for reading in readings {
                    if !alternatives.contains(&reading) {
                        alternatives.push(reading);
                    }
                }
                if incomplete {
                    unreadable = true;
                    out.unread_commands.push(program.to_string());
                }
                // A word whose text reads as an assignment, but which the
                // shell runs because a quote stands in its name or `=`, is
                // skipped by a reader that has only the text; the same
                // program spelled as the relative path it is reads as the
                // program everywhere. Only a word holding `/` can name a
                // guarded program, and its name, before the `=`, never
                // starts with `/`.
                if leading_word(program, taker) == LeadingWord::Assignment && program.contains('/')
                {
                    let mut spelled = marks.clone();
                    spelled[at] = format!("{}{}{marked}", literal_mark('.'), literal_mark('/'));
                    alternatives.push(requote_words(&spelled));
                }
            }
        }
        // A reading goes before the command it reads, so a reader that
        // walks the line in order (the directories it runs in, TSK-216)
        // gives it the directory the command starts in, never one the
        // command itself may have moved to. The command as the shell joins
        // its expansions is a reading of its own, with no unread word.
        let joined_first = out.segments.len();
        if let Some(joined) = joined_expansion_reading(&seg) {
            expand_bodies(vec![joined], out, depth, literals, git_bodies);
        }
        let joined_within = joined_first..out.segments.len();
        let first = out.segments.len();
        expand_bodies(alternatives, out, depth, literals, git_bodies);
        let within = first..out.segments.len();
        // Only the line's own top level: an assignment inside a body or a
        // subshell may not outlive it.
        if depth == 1 {
            literals.note(&words);
        }
        out.segments.push(seg);
        if !joined_within.is_empty() {
            out.readings.push(Reading {
                within: joined_within,
                of: out.segments.len() - 1,
                unread: None,
            });
        }
        if !within.is_empty() {
            out.readings.push(Reading {
                within,
                of: out.segments.len() - 1,
                unread,
            });
        }
        if unreadable && !out.segments.iter().any(|s| s == PROGRAM_UNREAD) {
            out.segments.push(PROGRAM_UNREAD.to_string());
        }
        expand_bodies(bodies, out, depth, literals, git_bodies);
    }
}

/// The command `segment` as the shell reads an unquoted `${…}` or `$[…]`
/// expansion that holds a blank, when that changes the program it runs or
/// the words in front of it (TSK-1456). The shell keeps such an expansion in
/// one word, blanks included, while [`shell_words`] splits the word at them,
/// so a value holding one in front of the program would hide the program.
/// The reading holds one unknown value in place of each such expansion. A
/// command whose words up to its program are the same either way has no
/// reading: its arguments keep the split reading alone.
fn joined_expansion_reading(segment: &str) -> Option<String> {
    let joined = join_spaced_expansions(segment)?;
    let up_to_program = |text: &str| {
        let (mut words, mut marks) = command_argv_marked(text);
        let written = words.len();
        strip_reserved_words(&mut words);
        marks.drain(..written - words.len());
        let end = launched_at_written(&words, Some(&marks)).map_or(words.len(), |(at, _)| at + 1);
        words.truncate(end);
        words
    };
    (up_to_program(&joined) != up_to_program(segment)).then_some(joined)
}

/// `segment` with each unquoted `${…}` or `$[…]` expansion that holds a
/// blank replaced by one unknown value ([`substitution_placeholder`]), or
/// `None` when it has none. Quotes and escapes are read as
/// [`split_into_segments`] reads them; an expansion with no close stays as
/// written.
fn join_spaced_expansions(segment: &str) -> Option<String> {
    let chars: Vec<char> = segment.chars().collect();
    let mut out = String::with_capacity(segment.len());
    let mut joined = false;
    let (mut single, mut ansi_c, mut double) = (false, false, false);
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if single {
            out.push(c);
            if ansi_c && c == '\\' {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 1;
                }
            } else if c == '\'' {
                single = false;
            }
            i += 1;
            continue;
        }
        match c {
            '\\' => {
                out.push(c);
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 1;
                }
            }
            '\'' if !double => {
                single = true;
                ansi_c = out.ends_with('$') && !out.ends_with("\\$");
                out.push(c);
            }
            '"' => {
                double = !double;
                out.push(c);
            }
            '$' if !double => match expansion_end(&chars, i + 1) {
                Some(end) if chars[i..end].iter().any(|c| matches!(c, ' ' | '\t' | '\n')) => {
                    out.push(substitution_placeholder(false));
                    joined = true;
                    i = end;
                    continue;
                }
                _ => out.push(c),
            },
            _ => out.push(c),
        }
        i += 1;
    }
    joined.then_some(out)
}

/// The index just past the close of the `${…}` or `$[…]` expansion whose
/// opening bracket is at `open`, counting nested brackets of its kind
/// outside quotes and escapes; `None` when `open` holds no such bracket or
/// the expansion does not close.
fn expansion_end(chars: &[char], open: usize) -> Option<usize> {
    let opener = *chars.get(open)?;
    let close = match opener {
        '{' => '}',
        '[' => ']',
        _ => return None,
    };
    let mut depth = 0usize;
    let (mut single, mut double) = (false, false);
    let mut i = open;
    while let Some(&c) = chars.get(i) {
        match c {
            '\\' if !single => i += 1,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            _ if single || double => {}
            _ if c == opener => depth += 1,
            _ if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Expand each body one level deeper than the segment that carries it; past
/// [`NESTING_LIMIT`], the [`NESTING_UNREAD`] marker.
fn expand_bodies(
    bodies: Vec<String>,
    out: &mut Expanded,
    depth: usize,
    literals: &mut Literals,
    git_bodies: bool,
) {
    if bodies.is_empty() {
        return;
    }
    if depth > NESTING_LIMIT {
        if !out.segments.iter().any(|s| s == NESTING_UNREAD) {
            out.segments.push(NESTING_UNREAD.to_string());
        }
        return;
    }
    for body in bodies {
        let mut inner = Vec::new();
        split_into_segments(&body, &mut inner, depth, false);
        expand_segments(inner, out, depth + 1, literals, git_bodies);
    }
}

/// The other readings of a command whose word at `at` is
/// [`LeadingWord::Unplaced`], as shell text (TSK-1456): the command with
/// that word read as an assignment, so left out, and, when the word holds
/// braces, with the word read as the words brace expansion makes of it
/// ([`brace_expand`]). The reading with the word as the program is the
/// segment itself, so every reading is judged. `marks` are the command's
/// words as written ([`ShellWord::marked`]), so only braces the shell reads
/// unquoted expand. The flag is true when brace expansion is past what the
/// guard reads: the caller refuses, while keeping the completed readings.
pub(crate) fn other_readings(marks: &[String], at: usize) -> (Vec<String>, bool) {
    let mut without = marks.to_vec();
    let word = without.remove(at);
    let mut readings = vec![requote_words(&without)];
    if word.contains('{') {
        let Some(list) = brace_expand(&word) else {
            return (readings, true);
        };
        if list.len() > 1 {
            readings.push(replaced_word(marks, at, list));
        }
    }
    (readings, false)
}

/// Words as written ([`ShellWord::marked`]) with the word at `at` replaced
/// by `list`, as shell text ([`requote`]).
fn replaced_word(marks: &[String], at: usize, list: Vec<String>) -> String {
    let mut listed = marks[..at].to_vec();
    listed.extend(list);
    listed.extend_from_slice(&marks[at + 1..]);
    requote_words(&listed)
}

/// How zsh reads a word as written ([`ShellWord::marked`]) that may start
/// with an unquoted `=`.
enum ZshPath {
    /// `=name`: the path of `name`.
    Name(String),
    /// `=(…)`, which runs a file the guard cannot read.
    Unreadable,
    /// Any other word.
    Plain,
}

/// The name zsh's `=name` gives the path of, for a word as written whose
/// `=` is unquoted.
fn zsh_path_name(marked: &str) -> ZshPath {
    match marked.strip_prefix('=') {
        Some(name) if name.starts_with('(') => ZshPath::Unreadable,
        Some(name) if !name.is_empty() => ZshPath::Name(name.to_string()),
        _ => ZshPath::Plain,
    }
}

/// The other commands a segment runs when the shell rewrites its program
/// word at `at` before it looks the program up (TSK-1456 AC-9), as shell
/// text: a brace list (Bash, zsh) is the words it expands to
/// ([`brace_expand`]), and zsh's `=name`, the `=` unquoted, is the path of
/// `name`, so it is judged as `name`; zsh reads a `=` that brace expansion
/// leaves at the front the same way. `marks` are the words as written
/// ([`ShellWord::marked`]), so a quoted brace or `=` is text. The segment
/// as written stays judged too, for a shell that reads the word literally.
/// `None` for zsh's `=(…)`, so the caller refuses the line.
pub(crate) fn program_readings(marks: &[String], at: usize) -> Option<Vec<String>> {
    let word = marks[at].as_str();
    let mut readings = Vec::new();
    match zsh_path_name(word) {
        ZshPath::Unreadable => return None,
        ZshPath::Name(name) => readings.push(replaced_word(marks, at, vec![name])),
        ZshPath::Plain => {}
    }
    if word.contains('{') {
        if let Some(list) = brace_expand(word).filter(|list| list != &[word.to_string()]) {
            match zsh_path_name(&list[0]) {
                ZshPath::Unreadable => return None,
                ZshPath::Name(name) => {
                    let mut named = list.clone();
                    named[0] = name;
                    readings.push(replaced_word(marks, at, named));
                }
                ZshPath::Plain => {}
            }
            readings.push(replaced_word(marks, at, list));
        }
    }
    Some(readings)
}

/// Whether a program word as written ([`ShellWord::marked`]) is a pattern
/// the guard cannot fill in: an unquoted glob (other than the `[` and `[[`
/// test commands) or unquoted braces past what [`brace_expand`] reads
/// (TSK-1456 AC-9).
fn unread_pattern(word: &str) -> bool {
    (has_glob(word) && !matches!(word, "[" | "[["))
        || (word.contains('{') && brace_expand(word).is_none())
}

/// The program names an unread program word is always judged under
/// ([`unread_program_readings`]).
const GUARDED_NAMES: &[&str] = &["gh", "claude", "codex", "grok"];

/// The commands a segment may run when the guard cannot fill in its program
/// word at `at`, an environment value or a pattern (TSK-1456 AC-9), as
/// shell text, so the line is refused when any of them is refused: the
/// command under each name in [`GUARDED_NAMES`]; under `git` when an
/// argument is a git builtin (a first word that is an alias of the
/// repository is judged by git-guard on the command itself,
/// [`check_unread_git_alias`]); under `sh` when
/// the first argument is a short option cluster holding `c`; and, as a
/// launcher, the command from each later word that is not an option, up to
/// the first word that is itself unread, whose own readings go on from
/// there, each also under `eval` when its words hold a blank or shell
/// syntax that `eval` parses again (`eval` takes no options, so its words
/// start where the launcher's do). `marks` are the words as written
/// ([`ShellWord::marked`]), so each reading keeps their quoting. `None`
/// past [`UNREAD_ARGS_LIMIT`] arguments.
pub(crate) fn unread_program_readings(marks: &[String], at: usize) -> Option<Vec<String>> {
    let marked_args = &marks[at + 1..];
    if marked_args.len() > UNREAD_ARGS_LIMIT {
        return None;
    }
    let args: Vec<String> = marked_args.iter().map(|arg| unmarked(arg)).collect();
    let with = |name: &str| {
        let mut named = marks[..at].to_vec();
        named.push(name.to_string());
        named.extend_from_slice(marked_args);
        requote_words(&named)
    };
    let mut readings: Vec<String> = GUARDED_NAMES.iter().map(|name| with(name)).collect();
    if args.iter().any(|arg| GIT_BUILTINS.contains(&arg.as_str())) {
        readings.push(with("git"));
    }
    if args.first().is_some_and(|arg| {
        arg.len() > 1
            && arg.starts_with('-')
            && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
            && arg.contains('c')
    }) {
        readings.push(with("sh"));
    }
    let parsed_again = |words: &[String]| {
        words.iter().any(|word| {
            word.contains(|c: char| {
                shell_blank(c)
                    || matches!(
                        c,
                        ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\'' | '"' | '\\' | '`'
                    )
            })
        })
    };
    for (k, arg) in args.iter().enumerate() {
        if arg.starts_with('-') {
            continue;
        }
        let mut launched = marks[..at].to_vec();
        launched.extend_from_slice(&marked_args[k..]);
        readings.push(requote_words(&launched));
        if parsed_again(&args[k..]) {
            let mut evaluated = marks[..at].to_vec();
            evaluated.push("eval".to_string());
            evaluated.extend_from_slice(&marked_args[k..]);
            readings.push(requote_words(&evaluated));
        }
        if expands_marked(&marked_args[k]) || unread_pattern(&marked_args[k]) {
            break;
        }
    }
    Some(readings)
}

/// Whether the text of a command before a `(` is a file substitution's `<`
/// or `>` with nothing before it but keywords and assignments, so the file
/// the substitution makes is the program (`<(…) args`).
fn substitution_program(cur: &str) -> bool {
    let Some(before) = cur.strip_suffix(['<', '>']) else {
        return false;
    };
    if !(before.is_empty() || before.ends_with(shell_blank)) {
        return false;
    }
    before
        .split(shell_blank)
        .filter(|word| !word.is_empty())
        .all(|word| {
            COMMAND_POSITION_WORDS.contains(&word)
                || leading_word(word, Taker::Shell) == LeadingWord::Assignment
        })
}

/// Whether the shell fills in part of `word` at run time: a `$`, a
/// backquote, or a substitution the segmenter lifted out.
pub(crate) fn expands(word: &str) -> bool {
    word.contains(['$', '`', '\u{1}', '\u{2}'])
}

/// The literal values a line assigns at its top level, in the order its
/// segments run: a segment of assignments only, or the operands of
/// `export`, `declare`, `typeset`, `local` and `readonly`. A value that
/// expands a name with no literal, or a name assigned twice with different
/// values, has none, so a word that uses it stays unread.
#[derive(Debug, Default)]
struct Literals(BTreeMap<String, Option<String>>);

/// A simple command's words with the builtin wrappers `command` and
/// `builtin` removed (TSK-379 review round 9): `command export X=y` and
/// `builtin declare -x X=y` assign in the current shell as the plain forms
/// do. `command -v` and `-V` only look a name up, so their words come back
/// empty; a `command` option the reader does not know is kept as written.
pub(crate) fn builtin_words(mut words: &[String]) -> &[String] {
    loop {
        match words.first().map(String::as_str) {
            Some("builtin") => words = &words[1..],
            Some("command") => {
                let options = words[1..]
                    .iter()
                    .take_while(|word| word.starts_with('-') && word.len() > 1)
                    .count();
                let flags = &words[1..=options];
                if flags.iter().any(|flag| flag.contains(['v', 'V'])) {
                    return &[];
                }
                if flags.iter().any(|flag| flag != "-p" && flag != "--") {
                    return words;
                }
                words = &words[1 + options..];
            }
            _ => return words,
        }
    }
}

impl Literals {
    /// Record the assignments of one segment's words.
    fn note(&mut self, words: &[String]) {
        fn assignment(w: &str) -> Option<(&str, &str)> {
            w.split_once('=')
                .filter(|(name, _)| !name.is_empty() && is_identifier(name))
        }
        let words = builtin_words(words);
        let declaring = matches!(
            words.first().map(String::as_str),
            Some("export" | "declare" | "typeset" | "local" | "readonly")
        );
        let rest = if declaring { &words[1..] } else { words };
        // Assignments in front of a command last only for that command.
        if !declaring && !rest.iter().all(|w| assignment(w).is_some()) {
            return;
        }
        for word in rest {
            let Some((name, value)) = assignment(word) else {
                continue;
            };
            let filled = self.fill(value);
            let value = (!expands(&filled)).then_some(filled);
            self.0
                .entry(name.to_string())
                .and_modify(|seen| {
                    if *seen != value {
                        *seen = None;
                    }
                })
                .or_insert(value);
        }
    }

    /// `text` with each name that has a literal replaced by it.
    fn fill(&self, text: &str) -> String {
        if !text.contains('$') {
            return text.to_string();
        }
        let vars: Vec<(String, String)> = self
            .0
            .iter()
            .filter_map(|(name, value)| value.clone().map(|v| (name.clone(), v)))
            .collect();
        crate::security::startup::substitute_with(text, &vars)
    }

    /// Whether every expansion in `word` has a literal.
    fn resolves(&self, word: &str) -> bool {
        !expands(&self.fill(word))
    }

    /// A command's words as shell text with the literals filled in: a
    /// filled word splits at blanks as the shell splits an unquoted
    /// expansion; every other word stays one word.
    fn fill_words(&self, words: &[String]) -> String {
        words
            .iter()
            .map(|word| {
                if expands(word) {
                    self.fill(word)
                } else {
                    quote_words(std::slice::from_ref(word))
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Known shells and shell builtins that consume inline code. Unknown programs
/// and file operands retain their own best-effort input rules.
pub(crate) fn script_reader(words: &[String]) -> Option<(&str, &[String])> {
    let (program, args) = strip_launchers(words)?;
    let name = basename(program);
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "--version" | "--help"))
    {
        return None;
    }
    (is_shell(name) || matches!(name, "source" | "." | "eval")).then_some((name, args))
}

/// Words after -s are positional arguments, even when they look like filenames.
pub(crate) fn reads_shell_stdin(words: &[String]) -> bool {
    script_reader(words).is_some_and(|(name, args)| {
        if matches!(name, "source" | ".") {
            return args.first().is_some_and(|a| a == "/dev/stdin");
        }
        if name == "eval" || has_shell_code_option(args) {
            return false;
        }
        let mut at = 0;
        let mut stdin = false;
        while let Some(arg) = args.get(at) {
            if arg == "--" {
                at += 1;
                break;
            }
            if !arg.starts_with(['-', '+']) {
                break;
            }
            if arg.starts_with('-') && !arg.starts_with("--") && arg.contains('s') {
                stdin = true;
            }
            at += if matches!(
                arg.as_str(),
                "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file"
            ) {
                2
            } else {
                1
            };
        }
        stdin || args.get(at).is_none_or(|a| a == "/dev/stdin" || a == "-")
    })
}

/// The command texts a simple command carries: env -S, shell -c, eval,
/// launcher strings, runner bodies, and commands supplied to xargs or find.
fn carried_commands(toks: &[String]) -> Vec<String> {
    let mut words = toks.to_vec();
    strip_reserved_words(&mut words);
    let toks = words.as_slice();
    if let Some(command) = env_split_command(toks) {
        return vec![command];
    }
    let Some((prog, args)) = strip_launchers(toks) else {
        return Vec::new();
    };
    let name = launcher_name(prog);
    if is_shell(name)
        || (name != "eval" && script_reader(toks).is_some() && shell_c_argument(args).is_some())
    {
        // `-c`/`--command`, or a clustered short flag containing `c`
        // (`-lc`, `-ec`): the wrapped command is the following argument.
        // It runs in the directory its launchers move to (`env -C DIR
        // sh -c ...`), which the body carries as its own leading `cd`
        // so every check that follows directories sees it (TSK-216
        // round 5).
        let Some(inner) = shell_inline_code(name, args) else {
            return Vec::new();
        };
        vec![launched_script(toks, &inner)]
    } else if name == "eval" {
        // `eval '<cmd>'` runs its (joined) arguments as a command.
        vec![crate::security::composed::paths::eval_body(args)]
    } else if let Some(args) = runners::arguments(prog, args) {
        // Active integrity checks use the fallible reader; other security
        // readers still inspect every command the option table can read.
        runners::carried(&args)
    } else if name == "sed" {
        sed_run_commands(args)
    } else {
        launcher_commands(name, args)
    }
}

/// Carry launcher directory changes with code from every input route.
pub(crate) fn launched_script(words: &[String], script: &str) -> String {
    let mut text = String::new();
    for dir in launcher_effects(words).0 {
        text.push_str("cd ");
        text.push_str(&quote_words(&[dir.to_string()]));
        text.push_str(" && ");
    }
    text.push_str(script);
    text
}

/// Every command a Git call on the line runs itself, with the directory
/// Git runs it in: an option or operand command (`rebase -x`, `bisect
/// run`, `submodule foreach`, filter-branch filters, `difftool -x`,
/// send-email hooks, transport programs), a configured or `-c` command the
/// subcommand uses, a program from its environment, and an alias body,
/// read through every nesting level. Exec-guard judges each one as a
/// command of its own (TSK-1002 Fable review 15).
///
/// # Errors
///
/// Why a runner, its command or its directory cannot be read.
pub(crate) fn git_runner_bodies(command: &str, cwd: &Path) -> Result<Vec<GitRunnerBody>, String> {
    Ok(runners::read(command, cwd)?
        .into_iter()
        .map(|body| GitRunnerBody {
            command: body.command,
            directory: body.directory,
            helper: body.helper,
        })
        .collect())
}

/// Whether a runner body is a credential-helper value, and how Git runs it
/// (TSK-1479).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HelperKind {
    /// Not a `credential.helper` or `credential.<url>.helper` value.
    NotHelper,
    /// A helper value Git runs as written: a leading `!` or an absolute
    /// path.
    AsWritten,
    /// A helper name Git runs as `git credential-<name>`.
    Named,
}

/// A command a Git call runs itself, as [`git_runner_bodies`] reads it.
pub(crate) struct GitRunnerBody {
    /// The command as Git runs it, without a helper's leading `!`.
    pub command: String,
    /// The directory Git runs it in.
    pub directory: PathBuf,
    /// Whether the command is a credential-helper value, and how Git runs
    /// it.
    pub helper: HelperKind,
}

/// The environment variables whose value is a program Git runs, as the
/// runner catalog lists them.
pub(crate) fn git_program_environment() -> impl Iterator<Item = &'static str> {
    runners::program_environment_names()
}

/// The refusal for a Git runner the guard cannot read.
pub(crate) fn git_runner_unread(why: &str) -> Violation {
    runners::unread(why)
}

/// The first hook-integrity write among the Git runner bodies
/// [`git_runner_bodies`] read: exec-guard judges the same runner bodies and
/// directories as git-guard.
pub(crate) fn git_runner_write_violation_in(
    bodies: &[GitRunnerBody],
    cwd: &Path,
    level: PolicyLevel,
) -> Option<Violation> {
    if !level.is_active() {
        return None;
    }
    for GitRunnerBody {
        command, directory, ..
    } in bodies
    {
        let expanded = expand_shell_commands(command);
        let run = run_dirs(&expanded.segments, directory);
        for segment in &expanded.segments {
            let mut words = shell_tokens(segment);
            strip_reserved_words(&mut words);
            if let Some(finding) =
                integrity_write_in_run(&words, &redirect_writes(segment), level, &run, cwd, command)
            {
                return Some(finding);
            }
        }
        if let Some(finding) = crate::security::startup::evaluate_with(
            command,
            directory,
            &crate::security::startup::StartupEnv::from_process_at(directory),
            level,
        )
        .into_iter()
        .next()
        {
            return Some(finding);
        }
    }
    None
}

/// The shell commands a `sed` runs through GNU `e` and the `e` flag of `s`,
/// decoded as GNU decodes them, so they are judged as a nested shell body
/// (`sh -c '...'`) in the directory sed runs in: every writer check applies
/// to them, a program option included (TSK-290 review round 4). Only the
/// script text on the command line is read here; the commands of a `-f`
/// script file are judged the same way where the directory is known
/// ([`sed_file_command_violation`]). A script the reader does not model has
/// no commands to run as a body.
fn sed_run_commands(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for spec in SED_GRAMMARS {
        let texts: Vec<&str> = sed_script_pieces(args, spec)
            .into_iter()
            .filter_map(|piece| match piece {
                SedPiece::Text(text) => Some(text),
                SedPiece::File(_) => None,
            })
            .collect();
        let reading = crate::security::sed_script::read_script(&texts.join("\n"));
        if reading.unmodelled.is_some() {
            continue;
        }
        for command in reading.commands {
            if !out.contains(&command) {
                out.push(command);
            }
        }
    }
    out
}

/// Words as shell text that reads back as the same words. Double quotes
/// keep a `$` or a backtick live, so a later check still sees an expansion
/// the words may hold.
fn quote_words(words: &[String]) -> String {
    words
        .iter()
        .map(|w| format!("\"{}\"", w.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The commands the launcher `name` runs from `args`, as shell text: the
/// string `flock FILE -c`, `script -c` and `watch` hand to a shell, the
/// commands `parallel` builds from its template and `:::` inputs, and the
/// command words after `flock FILE`, `script FILE` (BSD and macOS),
/// `setsid` and `unbuffer`. For `xargs` and `find -exec`, whose command
/// gets arguments the guard cannot see, only a git command or one that
/// carries a command string, the forms git-guard judges there; the
/// integrity checks read those wrappers on their own ([`wrapped_violation`]).
/// Empty for any other program.
pub(crate) fn launcher_commands(name: &str, args: &[String]) -> Vec<String> {
    if !COMMAND_CARRIERS.contains(&name) {
        return Vec::new();
    }
    let judged = |words: &[String]| {
        strip_launchers(words).is_some_and(|(program, _)| basename(program) == "git")
            || !carried_commands(words).is_empty()
    };
    match name {
        "flock" => flock_command(args).into_iter().collect(),
        "script" => script_command(args).into_iter().collect(),
        "watch" => watch_command(args).into_iter().collect(),
        "parallel" => parallel_commands(args),
        "setsid" | "unbuffer" => {
            let at = args
                .iter()
                .position(|a| !a.starts_with('-'))
                .unwrap_or(args.len());
            let words = &args[at..];
            (!words.is_empty())
                .then(|| quote_words(words))
                .into_iter()
                .collect()
        }
        "xargs" => xargs_command(args)
            .filter(|words| judged(words))
            .map(quote_words)
            .into_iter()
            .collect(),
        "find" => args
            .iter()
            .enumerate()
            .filter(|(_, word)| matches!(word.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
            .filter_map(|(at, _)| {
                let tail = &args[at + 1..];
                let end = tail
                    .iter()
                    .position(|w| w == ";" || w == "+")
                    .unwrap_or(tail.len());
                let words = &tail[..end];
                judged(words).then(|| quote_words(words))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The command `flock` runs: after its options (`-w` and `-E` take a
/// value) and the lock file, either a `-c CMD`, `-cCMD`, `--command CMD`
/// or `--command=CMD` string run by `sh -c` (TSK-242 review round 15), or
/// the command words. Short options run together (`-nc CMD`) are read
/// letter by letter. `None` with no command.
fn flock_command(args: &[String]) -> Option<String> {
    // The string of a `-c` or `--command` option word, the next word when
    // the option word does not carry it.
    let command_option = |at: usize| -> Option<Option<String>> {
        let a = args.get(at)?.as_str();
        if let Some(long) = a.strip_prefix("--") {
            return match long.split_once('=') {
                Some(("command", value)) => Some(Some(value.to_string())),
                None if long == "command" => Some(args.get(at + 1).cloned()),
                _ => None,
            };
        }
        let cluster = a.strip_prefix('-').filter(|c| !c.is_empty())?;
        for (offset, letter) in cluster.char_indices() {
            let attached = &cluster[offset + letter.len_utf8()..];
            match letter {
                'c' if attached.is_empty() => return Some(args.get(at + 1).cloned()),
                'c' => return Some(Some(attached.to_string())),
                'w' | 'E' => return None,
                _ => {}
            }
        }
        None
    };
    // Options before the lock file and after it, which getopt permutes.
    let skip_options = |mut at: usize| -> Result<usize, Option<String>> {
        while let Some(a) = args.get(at).map(String::as_str) {
            if a == "--" {
                return Ok(at + 1);
            }
            if !a.starts_with('-') || a.len() < 2 {
                break;
            }
            // Not valid before the file, but judged all the same.
            if let Some(command) = command_option(at) {
                return Err(command);
            }
            let valued = matches!(a, "--wait" | "--timeout" | "--conflict-exit-code")
                || a.strip_prefix('-')
                    .filter(|c| !c.starts_with('-'))
                    .is_some_and(|c| c.ends_with(['w', 'E']));
            at += 1 + usize::from(valued);
        }
        Ok(at)
    };
    let file = match skip_options(0) {
        Ok(file) => file,
        Err(command) => return command,
    };
    let start = match skip_options(file + 1) {
        Ok(start) => start,
        Err(command) => return command,
    };
    let rest = args.get(start..).unwrap_or_default();
    (!rest.is_empty()).then(|| quote_words(rest))
}

/// The command `script` runs: a `-c CMD` or `--command CMD` string
/// (util-linux, whose options may follow the file), else the command words
/// after the file (BSD and macOS: `script -q FILE CMD ...`). The scan stops
/// at the command words, so a `-c` there is the command's own. `None` with
/// no command.
fn script_command(args: &[String]) -> Option<String> {
    // Options that take a value: `-t TIME` (BSD) and util-linux's logs.
    const VALUED_LONG: &[&str] = &[
        "--log-in",
        "--log-out",
        "--log-io",
        "--log-timing",
        "--logging-format",
        "--echo",
        "--output-limit",
    ];
    let mut file_seen = false;
    let mut options = true;
    let mut at = 0;
    while let Some(a) = args.get(at).map(String::as_str) {
        if options && a == "--" {
            options = false;
            at += 1;
            continue;
        }
        if options && a.starts_with("--") {
            if a == "--command" {
                return args.get(at + 1).cloned();
            }
            if let Some(command) = a.strip_prefix("--command=") {
                return Some(command.to_string());
            }
            at += 1 + usize::from(VALUED_LONG.contains(&a));
            continue;
        }
        if let Some(cluster) = a.strip_prefix('-').filter(|c| options && !c.is_empty()) {
            at += 1;
            for (offset, letter) in cluster.char_indices() {
                let attached = &cluster[offset + letter.len_utf8()..];
                match letter {
                    'c' if attached.is_empty() => return args.get(at).cloned(),
                    'c' => return Some(attached.to_string()),
                    'B' | 'E' | 'I' | 'O' | 'm' | 'T' | 't' => {
                        if attached.is_empty() {
                            at += 1;
                        }
                        break;
                    }
                    _ => {}
                }
            }
            continue;
        }
        if !file_seen {
            file_seen = true;
            at += 1;
            continue;
        }
        return Some(quote_words(&args[at..]));
    }
    None
}

/// The string `watch` hands to `sh -c`: its words after its options (`-n`,
/// `-q` and `-s` take a value), joined by blanks. `None` with no command.
fn watch_command(args: &[String]) -> Option<String> {
    let mut at = 0;
    while let Some(a) = args.get(at).map(String::as_str) {
        if a == "--" {
            at += 1;
            break;
        }
        if !a.starts_with('-') || a.len() < 2 {
            break;
        }
        let valued = matches!(a, "--interval" | "--equexit" | "--shotsdir")
            || (!a.starts_with("--") && a.len() == 2 && a.ends_with(['n', 'q', 's']));
        at += 1 + usize::from(valued);
    }
    let words = args.get(at..).unwrap_or_default();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The commands `parallel` runs: its command template, and the template
/// with each `:::` input, quoted as one word, put in for `{}` or after it;
/// with no template,
/// each input is a command. moreutils' `parallel CMD -- ARGS` reads the
/// same way. `::::` names input files, which the guard cannot read.
/// The options GNU `parallel` reads a value for, as a separate word.
const PARALLEL_VALUED: &[&str] = &[
    "-j",
    "-P",
    "-S",
    "-a",
    "-d",
    "-E",
    "-I",
    "-N",
    "-n",
    "-L",
    "-l",
    "-s",
    "-C",
    "--jobs",
    "--sshlogin",
    "--arg-file",
    "--delimiter",
    "--colsep",
    "--max-args",
    "--max-lines",
    "--max-chars",
    "--tmpdir",
    "--results",
    "--joblog",
    "--timeout",
    "--delay",
    "--retries",
    "--tagstring",
    "--workdir",
    "--wd",
    "--basefile",
    "--return",
    "--halt",
    "--memfree",
    "--load",
    "--block",
    "--sshloginfile",
    "--env",
];

/// A GNU `parallel` input separator, or the `--` that ends its options.
fn parallel_separator(word: &str) -> bool {
    matches!(word, ":::" | ":::+" | "::::" | "::::+" | "--")
}

/// Where GNU `parallel`'s command template starts in `args`, after its
/// options, and whether `-q` or `--quote` is given, so the template's
/// words reach the command as written rather than through a shell.
pub(crate) fn parallel_template(args: &[String]) -> (usize, bool) {
    let mut at = 0;
    let mut quoted = false;
    while let Some(a) = args.get(at).map(String::as_str) {
        if parallel_separator(a) || !a.starts_with('-') || a.len() < 2 {
            break;
        }
        quoted |= matches!(a, "-q" | "--quote");
        at += 1 + usize::from(PARALLEL_VALUED.contains(&a));
    }
    (at.min(args.len()), quoted)
}

fn parallel_commands(args: &[String]) -> Vec<String> {
    let separator = parallel_separator;
    let (at, quoted) = parallel_template(args);
    let rest = args.get(at..).unwrap_or_default();
    let end = rest.iter().position(|w| separator(w)).unwrap_or(rest.len());
    // With `-q` each word of the command reaches it as written; without,
    // parallel joins them into a shell line.
    let template = if quoted {
        quote_words(&rest[..end])
    } else {
        rest[..end].join(" ")
    };
    let mut inputs = Vec::new();
    let mut files = false;
    for word in &rest[end..] {
        if separator(word) {
            files = word.starts_with("::::");
        } else if !files {
            inputs.push(word.as_str());
        }
    }
    if template.is_empty() {
        return inputs.into_iter().map(str::to_string).collect();
    }
    let mut commands = vec![template.clone()];
    for input in inputs {
        // parallel quotes an input it puts into the template.
        let input = quote_words(&[input.to_string()]);
        commands.push(if template.contains("{}") {
            template.replace("{}", &input)
        } else {
            format!("{template} {input}")
        });
    }
    commands
}

/// Where an `env -S` option word puts the string env splits.
enum SplitString<'a> {
    /// The next word (`-S`, `--split-string`, a cluster ending in `S` such
    /// as `-iS`, or an abbreviation such as `--split`).
    NextWord,
    /// The word itself (`-Scmd`, `-iScmd`, `--split-string=cmd`).
    Attached(&'a str),
}

/// How an `env` option word packs the command env runs into one string;
/// `None` for any other word.
fn env_split_option(word: &str) -> Option<SplitString<'_>> {
    if let Some(long) = word.strip_prefix("--") {
        let (name, value) = long
            .split_once('=')
            .map_or((long, None), |(n, v)| (n, Some(v)));
        return (!name.is_empty() && "split-string".starts_with(name))
            .then_some(value.map_or(SplitString::NextWord, SplitString::Attached));
    }
    let flags = word.strip_prefix('-')?;
    for (at, flag) in flags.char_indices() {
        match flag {
            'S' => {
                let rest = &flags[at + 1..];
                return Some(if rest.is_empty() {
                    SplitString::NextWord
                } else {
                    SplitString::Attached(rest)
                });
            }
            // An option that takes a value ends the cluster.
            'u' | 'C' | 'P' | 'a' | 'L' | 'U' => return None,
            _ => {}
        }
    }
    None
}

/// The command an `env -S` (`--split-string`, or an attached form) in front
/// of a simple command runs, as shell text the guard reads again: the words
/// before the option, the split string in its place, then the words after
/// it. env splits that string into the words it runs, at blanks and at the
/// `\_` escape, and they may hold more env options, assignments or a shell
/// `-c`, so the text is expanded like any other command. `None` when no
/// launcher in front uses `-S`.
pub(crate) fn env_split_command(tokens: &[String]) -> Option<String> {
    let mut idx = 0;
    loop {
        idx += tokens
            .get(idx..)
            .map_or(0, |rest| skip_leading(rest, Taker::Shell));
        let t = tokens.get(idx)?.as_str();
        if is_prefix_launcher(t) {
            idx = skip_launcher_options(t, tokens, idx + 1)?;
            continue;
        }
        if launcher_name(t) != "env" {
            return None;
        }
        // An env whose words the grammar cannot read has no split string
        // here; `launcher_effects` refuses it as a launcher it cannot read.
        let words = env_words(tokens, idx + 1).ok()?;
        let Some(at) = words.split else {
            idx = words.end;
            continue;
        };
        let (operand, after) = match env_split_option(&tokens[at])? {
            SplitString::Attached(text) => (text, at + 1),
            SplitString::NextWord => (tokens.get(at + 1)?.as_str(), at + 2),
        };
        // env reads `\_` in the string as a field separator, which the
        // shell kept inside one word (TSK-242 review round 15).
        let operand = operand.replace("\\_", " ");
        let rest = tokens.get(after..).unwrap_or_default();
        // Keep shell assignments as assignments when the command is read
        // again. Quoting the whole word would make it a program instead.
        let assigned = skip_leading(tokens, Taker::Shell);
        let prefix = tokens[..assigned]
            .iter()
            .map(|word| {
                let (name, value) = word.split_once('=').expect("shell assignment");
                format!("{name}={}", quote_words(&[value.to_string()]))
            })
            .chain(std::iter::once(quote_words(&tokens[assigned..at])))
            .collect::<Vec<_>>()
            .join(" ");
        return Some(format!("{prefix} {operand} {}", quote_words(rest)));
    }
}

/// The words env runs when a launcher in front uses `-S` or
/// `--split-string`: the words before the option, the split string read by
/// env's own grammar ([`env_split_string`]), then the words after it. The
/// result starts at the same launcher, so its env options, `-C` included,
/// are read again by [`env_words`] (TSK-1002 review 02). `None` when no
/// launcher uses `-S`; an error when the string uses a form the guard does
/// not read exactly.
pub(crate) fn env_split_argv(tokens: &[String]) -> Option<Result<Vec<String>, String>> {
    let mut idx = 0;
    loop {
        idx += tokens
            .get(idx..)
            .map_or(0, |rest| skip_leading(rest, Taker::Shell));
        let t = tokens.get(idx)?.as_str();
        if is_prefix_launcher(t) {
            idx = skip_launcher_options(t, tokens, idx + 1)?;
            continue;
        }
        if launcher_name(t) != "env" {
            return None;
        }
        let words = env_words(tokens, idx + 1).ok()?;
        let Some(at) = words.split else {
            idx = words.end;
            continue;
        };
        let (operand, after) = match env_split_option(&tokens[at])? {
            SplitString::Attached(text) => (text, at + 1),
            SplitString::NextWord => (tokens.get(at + 1)?.as_str(), at + 2),
        };
        // The option word itself goes; a cluster before it (`-iS`) keeps
        // its other letters.
        let mut out: Vec<String> = tokens[..at].to_vec();
        if let Some(letters) = tokens[at].strip_prefix('-').filter(|w| !w.starts_with('-')) {
            if let Some((before, _)) = letters.split_once('S') {
                if !before.is_empty() {
                    out.push(format!("-{before}"));
                }
            }
        }
        return Some(env_split_string(operand).map(|split| {
            out.extend(split);
            out.extend(tokens.get(after..).unwrap_or_default().iter().cloned());
            out
        }));
    }
}

/// `env -S`'s string split into words by env's grammar (GNU coreutils):
/// blanks separate words, `\_` outside quotes separates them too, single
/// quotes keep their text, and double quotes and bare words take the
/// escapes `\\ \" \' \_ \t \n \r \f \v \#`. A `$` (env expands `${NAME}`
/// from its environment), `\c`, a `#` that starts a comment, any other
/// escape or an unclosed quote is an error, so the caller refuses the
/// command instead of guessing it.
pub(crate) fn env_split_string(text: &str) -> Result<Vec<String>, String> {
    let unread = |what: &str| {
        Err(format!(
            "`env -S` string with {what}, which the guard does not read"
        ))
    };
    let mut words = Vec::new();
    let mut current: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '$') => return unread("a variable"),
            (Some(q), c) if c == q => quote = None,
            (Some('\''), '\\') => return unread("a backslash in single quotes"),
            (Some('\''), c) => current.get_or_insert_with(String::new).push(c),
            (_, '\\') => {
                let Some(next) = chars.next() else {
                    return unread("a trailing backslash");
                };
                let value = match next {
                    '_' if quote.is_none() => {
                        words.extend(current.take());
                        continue;
                    }
                    '_' => ' ',
                    '\\' | '"' | '\'' | '#' => next,
                    't' => '\t',
                    'n' => '\n',
                    'r' => '\r',
                    'f' => '\u{c}',
                    'v' => '\u{b}',
                    _ => return unread("an escape"),
                };
                current.get_or_insert_with(String::new).push(value);
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                current.get_or_insert_with(String::new);
            }
            (None, '#') if current.is_none() => return unread("a comment"),
            (None, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}') => {
                words.extend(current.take());
            }
            (_, c) => current.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        return unread("an unclosed quote");
    }
    words.extend(current);
    Ok(words)
}

/// Shells continue reading options after -c; the first operand is the code.
/// In particular, -o/+o and -O/+O consume an option name, not the script.
fn shell_code_option(args: &[String]) -> (bool, Option<&String>) {
    let mut at = 0;
    let mut code = false;
    while let Some(arg) = args.get(at) {
        if matches!(arg.as_str(), "--" | "-") {
            return (code, code.then(|| args.get(at + 1)).flatten());
        }
        if !arg.starts_with(['-', '+']) {
            return (code, code.then_some(arg));
        }
        let mut consumes_next = matches!(arg.as_str(), "--rcfile" | "--init-file");
        if arg.starts_with("--") {
            code |= arg == "--command";
        } else {
            let mut flags = arg[1..].chars().peekable();
            while let Some(flag) = flags.next() {
                code |= arg.starts_with('-') && flag == 'c';
                if matches!(flag, 'o' | 'O') {
                    consumes_next = flags.peek().is_none();
                    break;
                }
            }
        }
        at += if consumes_next { 2 } else { 1 };
    }
    (code, None)
}

pub(crate) fn shell_c_argument(args: &[String]) -> Option<&String> {
    shell_code_option(args).1
}

pub(crate) fn has_shell_code_option(args: &[String]) -> bool {
    shell_code_option(args).0
}

/// The directory pwsh starts its code in: the value of `-WorkingDirectory`,
/// an unambiguous abbreviation of it (`-wo`) or its `-wd` alias, read by
/// the parameter grammar of [`powershell_code`] up to the code or file. A
/// form that grammar cannot read makes [`powershell_code`] refuse the call.
pub(crate) fn powershell_working_directory(args: &[String]) -> Option<&str> {
    let mut found = None;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let option = arg.trim_start_matches(['-', '/', '\u{2013}', '\u{2014}', '\u{2015}']);
        if option == arg || option.is_empty() {
            break;
        }
        let option = option.to_ascii_lowercase();
        if option == "wd" || option.len() >= 2 && "workingdirectory".starts_with(&option) {
            found = args.get(at + 1).map(String::as_str);
            at += 2;
            continue;
        }
        let takes_value = [
            "executionpolicy",
            "windowstyle",
            "inputformat",
            "outputformat",
        ]
        .iter()
        .any(|name| name.starts_with(&option));
        let ends = ["command", "file", "encodedcommand"]
            .iter()
            .any(|name| name.starts_with(&option))
            || matches!(option.as_str(), "c" | "f" | "ec");
        if ends {
            break;
        }
        at += 1 + usize::from(takes_value);
    }
    found
}

/// Unknown parameters and encoded bodies never establish readable code.
fn powershell_code(args: &[String]) -> Option<String> {
    let unread = || Some("__unresolved_shell_code".to_string());
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let option = arg.trim_start_matches(['-', '/', '\u{2013}', '\u{2014}', '\u{2015}']);
        if option == arg {
            // Windows PowerShell's implicit command form. Treat other bare
            // forms as code too, preserving literal-path inspection.
            return Some(args[at..].join(" "));
        }
        let option = option.to_ascii_lowercase();
        if option.is_empty() {
            return unread();
        }
        if "encodedcommand".starts_with(&option) || option == "ec" {
            return unread();
        }
        if option == "c" || "command".starts_with(&option) && option.len() >= 3 {
            return args
                .get(at + 1)
                .map(|_| args[at + 1..].join(" "))
                .or_else(unread);
        }
        if option == "f" || "file".starts_with(&option) {
            return if args.get(at + 1).is_some() {
                None
            } else {
                unread()
            };
        }
        let flags = [
            "noprofile",
            "nologo",
            "noninteractive",
            "sta",
            "mta",
            "login",
        ];
        let values = [
            "executionpolicy",
            "workingdirectory",
            "windowstyle",
            "inputformat",
            "outputformat",
        ];
        // `-wd` is pwsh's alias of `-WorkingDirectory`.
        let option = if option == "wd" {
            "workingdirectory".to_string()
        } else {
            option
        };
        let choices: Vec<_> = flags
            .iter()
            .map(|name| (*name, false))
            .chain(values.iter().map(|name| (*name, true)))
            .filter(|(name, _)| name.starts_with(&option))
            .collect();
        let [(_, takes_value)] = choices.as_slice() else {
            return unread();
        };
        at += 1;
        if *takes_value {
            if args.get(at).is_none() {
                return unread();
            }
            at += 1;
        }
    }
    None
}

/// Shell-specific inline forms share the same body reader and reparse budget.
/// Fish's initialization commands execute before its main command.
pub(crate) fn shell_inline_code(program: &str, args: &[String]) -> Option<String> {
    let mut bodies = Vec::new();
    let normalized = program.to_ascii_lowercase();
    if matches!(normalized.trim_end_matches(".exe"), "powershell" | "pwsh") {
        return powershell_code(args);
    }
    let program = program.strip_suffix(".exe").unwrap_or(program);
    if program == "cmd" {
        return args
            .iter()
            .position(|arg| arg.eq_ignore_ascii_case("/c") || arg.eq_ignore_ascii_case("/k"))
            .map(|at| args[at + 1..].join(" "));
    }
    if program.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-')) == "fish" {
        let mut at = 0;
        while let Some(arg) = args.get(at) {
            if matches!(arg.as_str(), "-C" | "--init-command") {
                let Some(body) = args.get(at + 1) else {
                    return Some("__unresolved_shell_code".into());
                };
                bodies.push(body.clone());
                at += 2;
                continue;
            }
            if arg == "--command"
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('c'))
            {
                bodies.push(
                    shell_c_argument(&args[at..])
                        .cloned()
                        .unwrap_or_else(|| "__unresolved_shell_code".into()),
                );
                break;
            }
            if let Some(body) = arg
                .strip_prefix("--init-command=")
                .or_else(|| arg.strip_prefix("--command="))
                .or_else(|| arg.strip_prefix("-C").filter(|s| !s.is_empty()))
            {
                bodies.push(body.into());
            } else if !arg.starts_with('-') || arg == "--" {
                break;
            }
            at += 1;
        }
    } else {
        bodies.extend(shell_c_argument(args).cloned());
    }
    (!bodies.is_empty()).then(|| bodies.join("; "))
}

/// Split a command into simple-command segments, recursing into `$(…)` and
/// backtick substitutions. Honors single/double quotes; treats unquoted
/// newlines, `;`, `|`, `&`, `(`, `)`, and whitespace-bounded `{`/`}` as
/// boundaries. Parentheses zsh reads as part of a word ([`paren_in_word`]:
/// `word(D)`, `@(a)`, `rm (a|b)/x`) stay in that word, and the text inside
/// them is judged as commands as well.
///
/// Text the shell does not execute is not a segment: a comment (an unquoted
/// `#` that starts a word) and a heredoc body read as data. A body is data
/// only when every program in the pipeline that reads it is a known data
/// reader ([`reads_as_data`]: `cat > f <<EOF`, `git commit -F - <<EOF`), that
/// pipeline has no group or process substitution and does not continue past
/// the body, and the text it lands in cannot run (`code_context`: set for a
/// substitution whose output is a command, as in `bash -c "$(cat <<EOF …)"`,
/// or whose pipeline turns out to feed a non-reader). Any other body is read
/// as a script, the conservative default. A data body with an unquoted
/// delimiter still runs its `$(…)` and backtick substitutions. Inside
/// `(( … ))` and `$[ … ]` arithmetic, `<<` is a shift and `#` is not a
/// comment.
///
/// Residual (ADR-0009): a data body the same command later runs by another
/// route, such as a heredoc written to a file that a later segment executes,
/// or a data substitution stored in a variable that is later `eval`ed.
#[allow(clippy::too_many_lines)] // one character state machine
fn split_into_segments(command: &str, out: &mut Vec<String>, depth: usize, code_context: bool) {
    if depth > NESTING_LIMIT {
        // Text nested deeper than the guard reads is never passed as read:
        // the marker segment refuses the line (TSK-216 round 19).
        if !out.iter().any(|s| s == NESTING_UNREAD) {
            out.push(NESTING_UNREAD.to_string());
        }
        return;
    }
    let chars: Vec<char> = command.chars().collect();
    let mut cur = String::new();
    let mut in_single = false;
    let mut ansi_c = false;
    let mut in_double = false;
    // Open `((` arithmetic commands and `$[` arithmetic expansions.
    let mut arithmetic = 0usize;
    let mut bracket_arithmetic = 0usize;
    // Open `( … )` subshells and `{ … }` groups.
    let mut groups = 0usize;
    // Open parentheses attached to a word with no blank before them: a
    // zsh glob qualifier or group, or an extglob group (`word(D)`,
    // `@(a)`), which is part of the word, never a subshell (TSK-216
    // round 17).
    let mut word_parens = 0usize;
    // The end of the word group last judged as commands: a group nested
    // inside it was judged by that call, so each character is read once per
    // nesting level, never once per enclosing group (TSK-216 round 19).
    let mut judged_until = 0usize;
    // The pipeline a `)` last closed in: text after it with no separator
    // between continues that command, so a `<(` there is an argument.
    let mut closed_in: Option<usize> = None;
    // Heredocs opened on the current line; their bodies follow its newline.
    let mut heredocs: Vec<Heredoc> = Vec::new();
    let mut line = Line::default();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_single {
            cur.push(c);
            // In ANSI-C quoting `$'...'` a backslash escapes the next character,
            // a quote included.
            if ansi_c && c == '\\' && i + 1 < chars.len() {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '\'' {
                in_single = false;
                ansi_c = false;
            }
            i += 1;
            continue;
        }
        // Command substitution executes even inside double quotes.
        if c == '$' && chars.get(i + 1) == Some(&'(') {
            let (inner, ni) = capture_balanced(&chars, i + 2);
            line.substitution(inner, &cur, code_context, out, depth);
            // The segment keeps a placeholder for the text the shell will
            // substitute, so a word built from it is never read as known.
            cur.push(substitution_placeholder(in_double));
            i = ni;
            continue;
        }
        if c == '`' {
            let (inner, ni) = capture_backtick(&chars, i + 1);
            line.substitution(inner, &cur, code_context, out, depth);
            cur.push(substitution_placeholder(in_double));
            i = ni;
            continue;
        }
        if in_double {
            cur.push(c);
            // Keep shell escapes intact until shell_words removes quotes.
            // An escaped quote cannot end this region or expose code
            // parentheses as separate shell commands.
            if c == '\\'
                && chars
                    .get(i + 1)
                    .is_some_and(|next| matches!(next, '$' | '`' | '"' | '\\' | '\n'))
            {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if matches!(c, '<' | '=') && chars.get(i + 1) == Some(&'(') {
            let (inner, _) = capture_balanced(&chars, i + 2);
            if let Some(script) =
                crate::security::composed::paths::literal_input_script(&format!("{cur}<({inner})"))
            {
                split_into_segments(&script, out, depth + 1, true);
            }
        }
        match c {
            '\'' => {
                in_single = true;
                ansi_c = cur.ends_with('$') && !cur.ends_with("\\$");
                cur.push(c);
                i += 1;
            }
            '"' => {
                in_double = true;
                cur.push(c);
                i += 1;
            }
            '\\' => {
                cur.push(c);
                if i + 1 < chars.len() {
                    cur.push(chars[i + 1]);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '#' if arithmetic == 0
                && bracket_arithmetic == 0
                && word_parens == 0
                && starts_word(&chars, i) =>
            {
                // A comment runs to the end of the line; the newline itself
                // still ends the segment and starts any heredoc bodies.
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '\n' => {
                word_parens = 0;
                // A line ending in `|` continues its pipeline past the
                // heredoc bodies, so their readers are not all known yet.
                let continues = ends_with_pipe(&chars, i);
                line.end_segment(out, &mut cur, continues);
                i += 1;
                if !heredocs.is_empty() {
                    let docs = std::mem::take(&mut heredocs);
                    i = consume_heredoc_bodies(
                        &chars,
                        i,
                        &docs,
                        &line,
                        continues,
                        code_context,
                        out,
                        depth,
                    );
                }
                line.finish(continues, out, depth);
            }
            '(' if chars.get(i + 1) == Some(&'(') => {
                arithmetic += 1;
                line.end_segment(out, &mut cur, false);
                i += 2;
            }
            ')' if arithmetic > 0 && chars.get(i + 1) == Some(&')') => {
                arithmetic -= 1;
                line.end_segment(out, &mut cur, false);
                i += 2;
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                bracket_arithmetic += 1;
                cur.push_str("$[");
                i += 2;
            }
            ']' if bracket_arithmetic > 0 => {
                bracket_arithmetic -= 1;
                cur.push(c);
                i += 1;
            }
            '(' if paren_in_word(&cur) => {
                // zsh reads it as part of the word (a qualifier, group or
                // pattern), and Bash after a keyword as a subshell
                // (`if(rm x)`), so the text inside is also judged as
                // commands, and so is the code of a zsh `e` or `+`
                // qualifier (TSK-216 round 18).
                if i >= judged_until {
                    let (inner, end) = capture_word_group(&chars, i + 1);
                    split_into_segments(&inner, out, depth + 1, code_context);
                    for code in qualifier_code(&inner) {
                        split_into_segments(&code, out, depth + 1, code_context);
                    }
                    judged_until = end;
                }
                word_parens += 1;
                cur.push(c);
                i += 1;
            }
            ')' if word_parens > 0 => {
                word_parens -= 1;
                cur.push(c);
                i += 1;
            }
            // A group or process substitution in command position belongs to
            // the pipeline it sits in (`cat <<EOF | { bash; }`, `>(sh)`).
            '(' => {
                let in_pipeline =
                    cur.trim_matches(shell_blank).is_empty() || cur.ends_with(['<', '>']);
                if in_pipeline {
                    line.grouped.push(line.pipeline);
                }
                // A file substitution in the program position runs a file
                // the guard cannot read (TSK-1456 AC-9).
                if closed_in != Some(line.pipeline)
                    && substitution_program(&cur)
                    && !out.iter().any(|s| s == PROGRAM_UNREAD)
                {
                    out.push(PROGRAM_UNREAD.to_string());
                }
                line.end_segment(out, &mut cur, in_pipeline);
                groups += 1;
                i += 1;
            }
            ')' => {
                line.end_segment(out, &mut cur, false);
                closed_in = Some(line.pipeline);
                groups = groups.saturating_sub(1);
                i += 1;
            }
            ';' => {
                word_parens = 0;
                line.end_segment(out, &mut cur, false);
                i += 1;
            }
            // `<<<` is a here-string: its word is ordinary text on this line.
            '<' if chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') => {
                cur.push_str("<<<");
                i += 3;
            }
            '<' if arithmetic == 0 && bracket_arithmetic == 0 && chars.get(i + 1) == Some(&'<') => {
                if let Some((mut doc, end)) = parse_heredoc_operator(&chars, i) {
                    doc.pipeline = line.pipeline;
                    doc.in_group = groups > 0;
                    heredocs.push(doc);
                    cur.extend(&chars[i..end]);
                    i = end;
                } else {
                    cur.push_str("<<");
                    i += 2;
                }
            }
            '{' if i + 1 >= chars.len() || shell_blank(chars[i + 1]) => {
                let in_pipeline = cur.trim_matches(shell_blank).is_empty();
                if in_pipeline {
                    line.grouped.push(line.pipeline);
                }
                line.end_segment(out, &mut cur, in_pipeline);
                groups += 1;
                i += 1;
            }
            '}' if i == 0 || shell_blank(chars[i - 1]) => {
                line.end_segment(out, &mut cur, false);
                groups = groups.saturating_sub(1);
                i += 1;
            }
            // `&&` is a segment boundary; a `&` that is part of a redirect
            // operator (`>&`, `&>`, `2>&1`) is not — keep it with the segment so
            // redirect detection sees the whole `>&target`, not a bare `>`.
            '&' if chars.get(i + 1) != Some(&'&')
                && (cur.ends_with('>') || chars.get(i + 1) == Some(&'>')) =>
            {
                cur.push(c);
                i += 1;
            }
            '&' => {
                word_parens = 0;
                line.end_segment(out, &mut cur, false);
                i += if chars.get(i + 1) == Some(&'&') { 2 } else { 1 };
            }
            // `>|` is the clobber-redirect operator, not a pipe — keep it.
            '|' if i > 0 && chars[i - 1] == '>' => {
                cur.push(c);
                i += 1;
            }
            '|' => {
                word_parens = 0;
                let or = chars.get(i + 1) == Some(&'|');
                line.end_segment(out, &mut cur, !or);
                i += if or { 2 } else { 1 };
            }
            _ => {
                cur.push(c);
                i += 1;
            }
        }
    }
    line.end_segment(out, &mut cur, false);
    line.finish(false, out, depth);
}

/// The top-level segments of the line being split, each tagged with the
/// pipeline it belongs to, so the programs reading a heredoc are known when
/// its body starts.
#[derive(Default)]
struct Line {
    pipeline: usize,
    segments: Vec<(usize, String)>,
    /// Pipelines holding a group or process substitution, whose readers the
    /// guard does not resolve.
    grouped: Vec<usize>,
    /// Heredoc-bearing substitutions split as data, with their pipeline, to
    /// recheck once the line shows everything that reads their output.
    data_substitutions: Vec<(usize, String)>,
}

impl Line {
    /// Split a `$(…)`/backtick substitution opened after `prefix`. Output that
    /// can run makes its heredocs scripts; otherwise it is split as data now
    /// and, if it holds a heredoc, rechecked by [`Line::finish`].
    fn substitution(
        &mut self,
        inner: String,
        prefix: &str,
        code_context: bool,
        out: &mut Vec<String>,
        depth: usize,
    ) {
        let code = code_context || substitution_output_runs(prefix);
        split_into_segments(&inner, out, depth + 1, code);
        if !code && inner.contains("<<") {
            self.data_substitutions.push((self.pipeline, inner));
        }
    }

    /// `true` when every program of `pipeline` reads data and none of it is
    /// unresolved: no group or process substitution, and, when `continues`,
    /// not the pipeline still open past the line.
    fn pipeline_reads_data(&self, pipeline: usize, continues: bool) -> bool {
        let unresolved =
            self.grouped.contains(&pipeline) || (continues && pipeline == self.pipeline);
        !unresolved
            && self
                .segments
                .iter()
                .filter(|(p, _)| *p == pipeline)
                .all(|(_, segment)| reads_as_data(segment))
    }

    /// Close the line: re-split as script every data substitution whose
    /// pipeline turned out to feed a program that is not a data reader
    /// (`echo "$(cat <<EOF …)" | bash`), then start the next line.
    fn finish(&mut self, continues: bool, out: &mut Vec<String>, depth: usize) {
        for pair in self.segments.windows(2) {
            if pair[0].0 == pair[1].0 && reads_shell_stdin(&command_argv(&pair[1].1)) {
                if let Some(script) = crate::security::composed::paths::literal_output(&pair[0].1) {
                    let script = launched_script(&command_argv(&pair[1].1), &script);
                    split_into_segments(&script, out, depth + 1, true);
                }
            }
        }
        for (pipeline, inner) in std::mem::take(&mut self.data_substitutions) {
            if !self.pipeline_reads_data(pipeline, continues) {
                split_into_segments(&inner, out, depth + 1, true);
            }
        }
        self.segments.clear();
        self.grouped.clear();
    }

    /// End the current segment. `pipe` keeps the next segment in the same
    /// pipeline (`|`, or a line ending in `|`); any other boundary starts a
    /// new one.
    fn end_segment(&mut self, out: &mut Vec<String>, cur: &mut String, pipe: bool) {
        let text = std::mem::take(cur);
        // Only the shell's blanks are trimmed: a command ends in a no-break
        // space when its last word does (OS text rule, issue 79).
        let text = text.trim_matches([' ', '\t', '\n']);
        if !text.is_empty() {
            out.push(text.to_string());
            self.segments.push((self.pipeline, text.to_string()));
        }
        if !pipe {
            self.pipeline += 1;
        }
    }
}

/// `true` when the unquoted text before the newline at `i` ends with a pipe
/// (`|`, not `||`), so the pipeline continues on a later line.
fn ends_with_pipe(chars: &[char], i: usize) -> bool {
    let mut j = i;
    while j > 0 && matches!(chars[j - 1], ' ' | '\t') {
        j -= 1;
    }
    j > 0 && chars[j - 1] == '|' && (j < 2 || chars[j - 2] != '|')
}

/// Programs that read a heredoc body, or a substitution's output, as data and
/// never run it. Tools that can execute their input (`awk` `system()`, GNU
/// `sed e`, `perl`) are left out. `python`/`python3`/`node` run their input
/// in their own language, outside the guard's model: the documented
/// interpreter residual.
const HEREDOC_DATA_READERS: &[&str] = &[
    "cat", "tee", "echo", "printf", "grep", "sort", "head", "tail", "wc", "tr", "cut", "uniq",
    "diff", "jq", "base64", "python", "python3", "node",
];

/// `true` when `segment` reads its input as data: it only assigns, or runs one of
/// [`HEREDOC_DATA_READERS`], `git` in a subcommand that takes a message or
/// patch on stdin with no `-c`/`--config-env` global (either can make any
/// subcommand an alias that runs a shell), or `gh` in a subcommand that takes
/// a body. A body fed to anything else (a shell, `eval`, `ssh`, `sudo`,
/// `make`, a `$VAR` or a function) is read as a script.
fn reads_as_data(segment: &str) -> bool {
    let words = command_argv(segment);
    // A segment of only assignments runs no program and reads nothing. A
    // segment with no words at all is a redirect attached to what came before
    // it (`(bash) <<EOF`), whose reader is unknown.
    let Some((program, args)) = strip_launchers(&words) else {
        return !words.is_empty();
    };
    match basename(program) {
        "git" => {
            !args
                .iter()
                .any(|a| a == "-c" || a.starts_with("--config-env"))
                && git_subcommand(args).is_some_and(|(sub, _)| {
                    matches!(
                        sub,
                        "commit" | "tag" | "notes" | "hash-object" | "apply" | "am"
                    )
                })
        }
        "gh" => args
            .first()
            .is_some_and(|sub| matches!(sub.as_str(), "pr" | "issue" | "api" | "release" | "gist")),
        name => HEREDOC_DATA_READERS.contains(&name),
    }
}

/// `true` when the output of a substitution that opens after `prefix` (the
/// segment text so far) can run as a command: in command position
/// (`$(cat <<EOF …)`), or as an argument of a program that is not a data
/// reader (`bash -c "$(…)"`, `eval "$(…)"`, `sh <<< "$(…)"`). An assignment
/// (`x=$(…)`) or a reader (`gh pr create --body "$(…)"`) keeps it data.
fn substitution_output_runs(prefix: &str) -> bool {
    let argv = command_argv(prefix);
    match strip_launchers(&argv) {
        Some(_) => !reads_as_data(prefix),
        // No program: command position unless the words are all assignments.
        None => argv.is_empty() || skip_leading(&argv, Taker::Shell) < argv.len(),
    }
}

/// The deepest nesting of substitutions, shell bodies and word groups the
/// command reader follows; deeper text refuses the line ([`NESTING_UNREAD`]).
const NESTING_LIMIT: usize = 8;

/// The segment that stands for text nested deeper than [`NESTING_LIMIT`].
/// It is not a command any shell runs, and the integrity check refuses it.
pub(crate) const NESTING_UNREAD: &str = "\u{1}codeflow: nested deeper than the guard reads";

/// The segment that stands for a program word the guard cannot read
/// (TSK-1456 AC-9): a file substitution in the program position (`<(…)`,
/// `>(…)`, zsh's `=(…)`), whose file the shell runs, or an unread word
/// with more arguments than [`UNREAD_ARGS_LIMIT`]. Git-guard refuses it as
/// unclassifiable.
pub(crate) const PROGRAM_UNREAD: &str = "\u{1}codeflow: a program word the guard cannot read";

/// The most arguments an unread program word is judged with under each
/// reading ([`unread_program_readings`]); past it the line is refused.
const UNREAD_ARGS_LIMIT: usize = 64;

/// Words that leave the shell in command position, so a `(` after them
/// opens a subshell or a `case` pattern.
const COMMAND_POSITION_WORDS: &[&str] = &[
    "!", "{", "case", "coproc", "do", "elif", "else", "foreach", "function", "if", "in", "repeat",
    "select", "then", "time", "until", "while", "[[",
];

/// Whether a `(` that follows `cur` is read as part of a word: attached to
/// the word `cur` ends with (`word(D)`, `@(a)`), or in argument position
/// after a command word (`rm (a|b)/x`, a zsh pattern). zsh reads both as
/// pattern syntax. A `(` that opens the command, follows only keywords
/// (`if (`, `then (`) or starts a `case` line keeps the subshell reading,
/// and so does `<(` or `>(` written together, a process substitution; the
/// caller also judges the text inside a word's parentheses as commands
/// (TSK-216 rounds 17 and 18).
fn paren_in_word(cur: &str) -> bool {
    let attached = cur.chars().last().is_some_and(|c| !shell_blank(c));
    let trimmed = cur.trim_end_matches(shell_blank);
    let Some(last) = trimmed.chars().last() else {
        return false;
    };
    if matches!(last, '<' | '>' | '|' | '&') {
        return !attached;
    }
    let mut words = trimmed.split(shell_blank).filter(|word| !word.is_empty());
    let first = words.next().unwrap_or_default();
    first != "case"
        && !std::iter::once(first)
            .chain(words)
            .all(|w| COMMAND_POSITION_WORDS.contains(&w))
}

/// The text inside the parentheses opened before `start`, up to the
/// matching `)`, with quotes and escapes kept; and the index just past it.
fn capture_word_group(chars: &[char], start: usize) -> (String, usize) {
    let mut depth = 1;
    let mut text = String::new();
    let (mut single, mut double) = (false, false);
    let mut i = start;
    while let Some(&c) = chars.get(i) {
        match c {
            '\\' if !single => {
                text.push(c);
                if let Some(&next) = chars.get(i + 1) {
                    text.push(next);
                }
                i += 2;
                continue;
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return (text, i + 1);
                }
            }
            _ => {}
        }
        text.push(c);
        i += 1;
    }
    (text, i)
}

/// The shell code a zsh glob qualifier list runs: the string of an `e`
/// qualifier between its delimiters (`e:code:`, `e[code]`), and the
/// function or code an `+` qualifier names, read after quote removal.
/// Any `e` followed by a delimiter counts, so this can only read more
/// than zsh runs (TSK-216 round 18).
fn qualifier_code(group: &str) -> Vec<String> {
    let text: String = shell_tokens(group).join(" ");
    let chars: Vec<char> = text.chars().collect();
    let mut code = Vec::new();
    for (at, &c) in chars.iter().enumerate() {
        if c == 'e' {
            let Some(&open) = chars.get(at + 1) else {
                continue;
            };
            if open.is_alphanumeric() || shell_blank(open) {
                continue;
            }
            let close = match open {
                '(' => ')',
                '[' => ']',
                '{' => '}',
                '<' => '>',
                other => other,
            };
            if let Some(end) = chars[at + 2..].iter().position(|&d| d == close) {
                code.push(chars[at + 2..at + 2 + end].iter().collect());
            }
        } else if c == '+' {
            let rest: String = chars[at + 1..]
                .iter()
                .take_while(|&&d| !matches!(d, ',' | ')' | ':'))
                .collect();
            if !rest.trim_matches(shell_blank).is_empty() {
                code.push(rest);
            }
        }
    }
    code
}

/// `true` when the character at `i` begins a shell word, where an unquoted
/// `#` opens a comment. After a closing `)` or a backtick it continues the
/// word instead (`$(x)#y`), so neither counts.
pub(super) fn starts_word(chars: &[char], i: usize) -> bool {
    i == 0 || matches!(chars[i - 1], ' ' | '\t' | '\n' | ';' | '&' | '|' | '(')
}

/// A here-document opened on the current line, waiting for its body.
struct Heredoc {
    delimiter: String,
    /// Any quoting in the delimiter word (`'EOF'`, `"EOF"`, `\EOF`) makes the
    /// body literal; otherwise its `$(…)` and backticks still run.
    literal: bool,
    /// `<<-` strips leading tabs from the body and the terminator line.
    strip_tabs: bool,
    /// The pipeline of the line whose programs read the body.
    pipeline: usize,
    /// Opened inside a subshell or group, whose output may feed anything.
    in_group: bool,
}

/// Parse the `<<`/`<<-` operator at `start` and its delimiter word. Returns
/// the heredoc and the index just past the delimiter, or `None` when no
/// complete delimiter word follows or it holds an unquoted `$` or backtick,
/// whose expansion rules the guard does not model; the lines after it are then
/// read as commands.
fn parse_heredoc_operator(chars: &[char], start: usize) -> Option<(Heredoc, usize)> {
    let mut i = start + 2;
    let strip_tabs = chars.get(i) == Some(&'-');
    if strip_tabs {
        i += 1;
    }
    while matches!(chars.get(i), Some(' ' | '\t')) {
        i += 1;
    }
    let mut delimiter = String::new();
    let mut literal = false;
    let mut quote: Option<char> = None;
    while let Some(&c) = chars.get(i) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => delimiter.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    literal = true;
                }
                '\\' => {
                    literal = true;
                    if let Some(&next) = chars.get(i + 1) {
                        delimiter.push(next);
                        i += 1;
                    }
                }
                '$' | '`' => return None,
                c if shell_blank(c) || ";&|<>()".contains(c) => break,
                c => delimiter.push(c),
            },
        }
        i += 1;
    }
    if quote.is_some() || (delimiter.is_empty() && !literal) {
        return None;
    }
    Some((
        Heredoc {
            delimiter,
            literal,
            strip_tabs,
            pipeline: 0,
            in_group: false,
        },
        i,
    ))
}

/// Consume the bodies of the heredocs opened on the line that just ended,
/// starting at `start` (just past its newline), and return where command
/// text resumes. A body is data only when its pipeline reads data
/// ([`Line::pipeline_reads_data`]), it is not inside a group, and the text is
/// not in a code context; otherwise it is split as a script. A heredoc whose
/// terminator never appears is left in place, so the rest is still read as
/// commands: the conservative reading.
#[allow(clippy::too_many_arguments)]
fn consume_heredoc_bodies(
    chars: &[char],
    start: usize,
    docs: &[Heredoc],
    line: &Line,
    continues: bool,
    code_context: bool,
    out: &mut Vec<String>,
    depth: usize,
) -> usize {
    let mut i = start;
    for doc in docs {
        let Some((body, next)) = heredoc_body(chars, i, doc) else {
            return i;
        };
        if code_context || doc.in_group || !line.pipeline_reads_data(doc.pipeline, continues) {
            let readers = line
                .segments
                .iter()
                .filter(|(pipeline, segment)| {
                    *pipeline == doc.pipeline && script_reader(&command_argv(segment)).is_some()
                })
                .collect::<Vec<_>>();
            if readers.is_empty() {
                split_into_segments(&body, out, depth + 1, false);
            }
            for (_, reader) in readers {
                split_into_segments(
                    &launched_script(&command_argv(reader), &body),
                    out,
                    depth + 1,
                    false,
                );
            }
        } else if !doc.literal {
            body_substitutions(&body, out, depth + 1);
        }
        i = next;
    }
    i
}

/// The body lines of `doc` from `start` up to its terminator line, and the
/// index just past that line; `None` when the terminator never appears.
fn heredoc_body(chars: &[char], start: usize, doc: &Heredoc) -> Option<(String, usize)> {
    let mut body = String::new();
    let mut i = start;
    while i < chars.len() {
        let end = chars[i..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(chars.len(), |p| i + p);
        let line: String = chars[i..end].iter().collect();
        let line = if doc.strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        if line == doc.delimiter {
            return Some((body, (end + 1).min(chars.len())));
        }
        body.push_str(line);
        body.push('\n');
        i = end + 1;
    }
    None
}

/// Retain parameter expansions and split command substitutions in an unquoted
/// data heredoc. A backslash escapes `$` and `` ` ``.
fn body_substitutions(body: &str, out: &mut Vec<String>, depth: usize) {
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '$' if chars.get(i + 1) == Some(&'[') => {
                // Arithmetic in data heredocs changes variables too. Keep
                // the shell syntax so both guards use the same write scan.
                let rest: String = chars[i + 1..].iter().collect();
                if let Some(expression) = arithmetic_expansion(&rest) {
                    out.push(format!(": $[{expression}]"));
                }
                i += 2;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                // A data heredoc still evaluates parameter assignments. Keep
                // the expansion without interpreting its surrounding prose.
                if let Some(end) = chars[i + 2..].iter().position(|ch| *ch == '}') {
                    let end = i + 3 + end;
                    let parameter: String = chars[i..end].iter().collect();
                    out.push(format!(": {parameter}"));
                    // Nested command substitutions in the value also run.
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (inner, next) = capture_balanced(&chars, i + 2);
                split_into_segments(&inner, out, depth, false);
                i = next;
            }
            '`' => {
                let (inner, next) = capture_backtick(&chars, i + 1);
                split_into_segments(&inner, out, depth, false);
                i = next;
            }
            _ => i += 1,
        }
    }
}

/// Capture up to the matching `)` for a `$(` opened before `start`, honoring
/// nesting. Returns the inner text and the index just past the `)`.
pub(super) fn capture_balanced(chars: &[char], start: usize) -> (String, usize) {
    let mut depth = 1;
    let mut s = String::new();
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return (s, i + 1);
                }
            }
            _ => {}
        }
        s.push(chars[i]);
        i += 1;
    }
    (s, i)
}

/// Capture up to the closing backtick. Returns the inner text and the index
/// just past the backtick.
pub(super) fn capture_backtick(chars: &[char], start: usize) -> (String, usize) {
    let mut s = String::new();
    let mut i = start;
    while i < chars.len() {
        if chars[i] == '`' {
            return (s, i + 1);
        }
        s.push(chars[i]);
        i += 1;
    }
    (s, i)
}

/// The branches git ops could find checked out at one point of the line.
#[derive(Clone)]
struct Checkouts {
    /// The session repository's candidates.
    session: Vec<String>,
    /// `(normalized dir, candidates)` for retargeted repositories; `None` is
    /// the branch the repository had when the line started.
    dirs: Vec<(String, Vec<Option<String>>)>,
    /// Branches a checkout the guard could not place may have left checked
    /// out in any repository.
    anywhere: Vec<String>,
}

fn add_unique<T: PartialEq>(into: &mut Vec<T>, items: impl IntoIterator<Item = T>) {
    for item in items {
        if !into.contains(&item) {
            into.push(item);
        }
    }
}

impl Checkouts {
    fn in_dir(&self, dir: &str) -> Vec<Option<String>> {
        self.dirs
            .iter()
            .find(|(d, _)| d == dir)
            .map_or_else(|| vec![None], |(_, branches)| branches.clone())
    }

    fn set_dir(&mut self, dir: &str, branches: Vec<Option<String>>) {
        self.dirs.retain(|(d, _)| d != dir);
        self.dirs.push((dir.to_string(), branches));
    }

    /// Every branch either state allows.
    fn union(&self, other: &Self) -> Self {
        let mut out = self.clone();
        add_unique(&mut out.session, other.session.iter().cloned());
        add_unique(&mut out.anywhere, other.anywhere.iter().cloned());
        let mut dirs: Vec<&str> = self.dirs.iter().map(|(d, _)| d.as_str()).collect();
        add_unique(&mut dirs, other.dirs.iter().map(|(d, _)| d.as_str()));
        for dir in dirs {
            let mut branches = self.in_dir(dir);
            add_unique(&mut branches, other.in_dir(dir));
            out.set_dir(dir, branches);
        }
        out
    }

    /// `target` checked out at `place`; `narrows` replaces what was there,
    /// otherwise it joins it.
    fn check_out(&mut self, place: Option<&str>, target: &str, narrows: bool) {
        match place {
            None if narrows => self.session = vec![target.to_string()],
            None => add_unique(&mut self.session, [target.to_string()]),
            Some(dir) => {
                let mut branches = if narrows {
                    Vec::new()
                } else {
                    self.in_dir(dir)
                };
                add_unique(&mut branches, [Some(target.to_string())]);
                self.set_dir(dir, branches);
            }
        }
    }
}

/// The branches each git op in a line could run on (TSK-112). A chained
/// `checkout`, `switch` or rebase of a named branch moves them for the ops
/// after it, in the session repository and separately in each retargeted
/// directory. A move can fail, so it replaces the earlier branch only for the
/// commands of its own `&&` list; after `;`, a newline, or anywhere the guard
/// does not model the line, the earlier branch stays a candidate, as a `cd`
/// does for the directory.
struct BranchTracker {
    /// Where the current command could find things.
    now: Checkouts,
    planned: Vec<PathBuf>,
    /// Everywhere the current and-list could leave things, at whichever
    /// member it stops.
    list: Checkouts,
    /// A command earlier in the line wrote git configuration or moved a
    /// branch (which `includeIf "onbranch:…"` reads), so an alias read from
    /// disk now may not be what git runs.
    config_changed: bool,
    /// Earlier shell steps may invalidate the disk snapshot for discard checks.
    discard_state_changed: bool,
    /// A git command earlier in the line may have moved HEAD or changed an
    /// upstream, so a branch expression (`@{-1}`, `@{upstream}`) read from
    /// disk now may not be what git resolves when it runs.
    head_may_move: bool,
    /// The whole command line, for words the shell fills in.
    line: String,
}

impl BranchTracker {
    fn new(session: &str) -> Self {
        let start = Checkouts {
            session: vec![session.to_string()],
            dirs: Vec::new(),
            anywhere: Vec::new(),
        };
        Self {
            now: start.clone(),
            planned: Vec::new(),
            list: start,
            config_changed: false,
            discard_state_changed: false,
            head_may_move: false,
            line: String::new(),
        }
    }

    /// Enter a top-level command joined by `join`.
    fn begin(&mut self, join: Join) {
        if join == Join::Seq {
            self.now = self.list.union(&self.now);
            self.list = self.now.clone();
        }
    }

    /// Record a branch move at `places` (`None` is the session repository).
    /// Only a move at one known place on a modeled top-level command
    /// narrows; a move at one of several places joins each of them.
    fn check_out(&mut self, places: &[Option<String>], target: &str, narrows: bool) {
        let narrows = narrows && places.len() == 1;
        for place in places {
            let dir = place.as_deref().map(normalize_path);
            self.now.check_out(dir.as_deref(), target, narrows);
            self.list.check_out(dir.as_deref(), target, false);
        }
    }

    /// A move the guard could not place: the branch may now be checked out
    /// anywhere.
    fn check_out_anywhere(&mut self, target: &str) {
        add_unique(&mut self.now.anywhere, [target.to_string()]);
        add_unique(&mut self.list.anywhere, [target.to_string()]);
    }

    fn session(&self) -> &[String] {
        &self.now.session
    }

    fn in_dir(&self, dir: &str) -> Vec<Option<String>> {
        self.now.in_dir(&normalize_path(dir))
    }

    fn anywhere(&self) -> &[String] {
        &self.now.anywhere
    }
}

/// What the whole line reveals about moves the tracker cannot follow.
struct LineFacts {
    /// Some segment can move a shell's directory (`cd`, `pushd`, `source`, …).
    any_mover: bool,
    /// On a flat line: some *nested* segment can, or sets a variable.
    nested_mover: bool,
    /// Variables the line mentions that change what git reads.
    mentions: Mentions,
}

/// What a line may change about where git reads its repository and its
/// configuration.
#[allow(clippy::struct_excessive_bools)] // Independent facts may all hold on the same command line.
struct Mentions {
    /// A git location variable (`GIT_DIR`, …).
    location_var: bool,
    /// A parsed builtin or expansion that writes a configuration variable.
    shell_env: Option<String>,
    /// Transport cannot trust config supplied by the command being judged.
    transport_env: Option<String>,
    /// `GIT_CONFIG` itself, not one of the `GIT_CONFIG_*` variables.
    git_config_var: bool,
    /// A `git config` write whose order the guard does not model: anywhere
    /// on a line that is not flat, or nested in a substitution. Top-level
    /// writes on a flat line are followed in order.
    config_write: Option<String>,
}

impl LineFacts {
    fn read(segments: &[String], roles: Option<&[Option<Join>]>, command: &str) -> Self {
        let mut facts = Self {
            any_mover: false,
            nested_mover: false,
            mentions: Mentions {
                location_var: GIT_LOCATION_VARS.iter().any(|v| command.contains(v)),
                shell_env: segments
                    .iter()
                    .find_map(|segment| configuration_shell_change(segment))
                    .or_else(|| configuration_line_backstop(command)),
                transport_env: configuration_environment_change(command),
                git_config_var: command.match_indices("GIT_CONFIG").any(|(at, word)| {
                    !command[at + word.len()..]
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                }),
                config_write: None,
            },
        };
        for (idx, segment) in segments.iter().enumerate() {
            let mut tokens = shell_tokens(segment);
            let mut words = command_argv(segment);
            // `! cd x`, `then cd x`: the command runs all the same.
            strip_reserved_words(&mut tokens);
            strip_reserved_words(&mut words);
            let program = strip_launchers(&words).map(|(program, _)| program);
            let mover = cd_target(&tokens).is_some()
                || program.is_some_and(|p| git_target::moves_directory(p) || has_substitution(p));
            let nested = roles.is_some_and(|r| r[idx].is_none());
            let unordered = roles.is_none() || nested;
            if unordered
                && strip_launchers(&words).is_some_and(|(program, args)| {
                    matches!(program_kind(program), ProgramKind::Git)
                        && git_subcommand(args)
                            .is_some_and(|(sub, rest)| sub == "config" && !config_only_reads(rest))
                })
            {
                facts.mentions.config_write =
                    Some("a git config write whose order the guard cannot model".to_string());
            }
            if let Some(path) = redirect_writes(segment).targets.into_iter().find(|path| {
                let path = Path::new(path);
                path.ends_with("gitconfig")
                    || path.ends_with(".gitconfig")
                    || path.ends_with(".git/config")
                    || path.ends_with(".git/config.worktree")
                    || path.ends_with("git/config")
            }) {
                facts.mentions.config_write =
                    Some(format!("a redirect into configuration path `{path}`"));
            }
            facts.any_mover |= mover;
            let sets_var = program.is_none_or(|p| p == "export")
                && tokens.iter().any(|t| assignment(t).is_some());
            facts.nested_mover |= nested && (mover || sets_var);
        }
        facts
    }

    /// Where a git op can run and which variables it can see.
    fn moves_for<'r>(
        &self,
        shell: &'r ShellState,
        top_level: bool,
        tokens: &'r [String],
    ) -> Moves<'r> {
        let (cwd, tracked) = if !shell.flat() {
            let cwd = if self.any_mover {
                Cwd::Unknown("a directory change on a line the guard does not model".to_string())
            } else {
                Cwd::Paths(vec![String::new()])
            };
            (cwd, false)
        } else if !top_level && self.nested_mover {
            let why = "a directory or variable change inside a nested command".to_string();
            (Cwd::Unknown(why), false)
        } else {
            (shell.cwd.clone(), top_level)
        };
        // A configuration change the line makes outside the op's own words.
        let line_env = tracked
            .then(|| {
                shell
                    .vars
                    .keys()
                    .filter(|name| configuration_variable(name))
                    .min()
                    .map(|name| format!("environment variable {name}"))
            })
            .flatten()
            .or_else(|| self.mentions.shell_env.clone())
            .or_else(|| {
                (!tracked)
                    .then(|| self.mentions.transport_env.clone())
                    .flatten()
            });
        Moves {
            cwd,
            vars: tracked.then_some(&shell.vars),
            // A location variable the line sets outside the op's own launcher
            // environment is only modeled at top level of a flat line.
            location_unknown: self.mentions.location_var && !tracked,
            config_write: self.mentions.config_write.clone(),
            line_env: line_env.is_some(),
            transport_env: configuration_environment_trigger(tokens).or(line_env),
            git_config_var: self.mentions.git_config_var,
            narrows: tracked,
            tokens,
        }
    }
}

/// Where the line has moved the directory a git op runs in.
#[allow(clippy::struct_excessive_bools)] // Orthogonal location, config, transport and ordering evidence.
struct Moves<'r> {
    /// The directories the op could run in.
    cwd: Cwd,
    /// Variables the op's words can expand from (`None`: none are known).
    vars: Option<&'r HashMap<String, Val>>,
    /// A git location variable may be set in a way the guard cannot scope.
    location_unknown: bool,
    /// A parsed configuration write the alias reader cannot reproduce.
    config_write: Option<String>,
    /// The line changes Git's configuration environment outside the op's
    /// own assignments and launchers.
    line_env: bool,
    transport_env: Option<String>,
    /// The line mentions `GIT_CONFIG`, the file `git config` writes when
    /// no scope option names one.
    git_config_var: bool,
    /// The op is a modeled top-level command, so a branch move it makes
    /// holds for the rest of its `&&` list.
    narrows: bool,
    /// The op's full token list (its leading assignments and launchers).
    tokens: &'r [String],
}

fn check_authority(
    args: &[String],
    moved: &Moves<'_>,
    cwd: &Path,
    ctx: &GuardContext<'_>,
    violations: &mut Vec<Violation>,
    planned: &[PathBuf],
) {
    let transport = git_subcommand(args).is_some_and(|(sub, rest)| {
        matches!(sub, "fetch" | "pull" | "push")
            || super::ref_authority::remote_transport_args(sub, rest).is_some()
    });
    if let Some(trigger) = moved.transport_env.as_ref().filter(|_| transport) {
        violations.push(Violation::always_blocking(
            "git.policy_authority",
            format!("cannot verify the configured remote after changing {trigger}"),
            "use the configured remote without configuration environment overrides",
        ));
        return;
    }
    let specs = match compose_targets(args, moved) {
        Ok(specs) => specs,
        Err(reason) => {
            if transport {
                violations.push(Violation::always_blocking(
                    "git.policy_authority",
                    format!("cannot determine the transport repository: {reason}"),
                    "use a readable explicit repository and its configured remote",
                ));
            }
            return;
        }
    };
    for spec in specs {
        let mut target = spec
            .as_ref()
            .map_or_else(|| cwd.to_path_buf(), |s| cwd.join(&s.path));
        // Status on a same-line creation uses its source's authority.
        // Mutations still require a readable target and all branch checks.
        if git_subcommand(args).is_some_and(|(sub, _)| sub == "status")
            && planned.contains(&crate::security::outward::lexical_join(cwd, &target))
        {
            target = cwd.to_path_buf();
        }
        if let Err(reason) = super::landed_policy::load(&target) {
            let recovery = super::ref_authority::recovery_args(&target, args);
            if !recovery {
                violations.push(Violation::always_blocking(
                    "git.policy_authority",
                    reason,
                    "restore the named remote-tracking policy authority",
                ));
            }
        }
        // Another repository is judged by its own filesystem; one the
        // resolver cannot read may fold names (TSK-381 SF-5).
        let folds = spec.as_ref().map(|spec| {
            lookup(
                &Retarget {
                    path: &spec.path,
                    git_dir: spec.git_dir,
                },
                ctx,
            )
            .is_none_or(|repo| repo.case_insensitive)
        });
        if let Some(reason) = with_folds(folds, || super::ref_authority::check(&target, args)) {
            violations.push(Violation::always_blocking(
                "git.policy_authority",
                reason,
                "the operator repairs the configured remote; agents use its ordinary fetch mapping",
            ));
        }
    }
}

/// A program word the guard cannot fill in may be Git running an alias of
/// the repository (TSK-1456): when the command's first word that is not an
/// option is no Git builtin, each alias it names is judged as literal `git`
/// judges it, and one the guard cannot read refuses as it does for literal
/// `git`. A builtin is judged through the command's `git` reading
/// ([`unread_program_readings`]); a word that is no alias names a `git-`
/// program, which the line could run by its own name as well.
fn check_unread_git_alias(
    args: &[String],
    branches: &mut BranchTracker,
    moved: &Moves<'_>,
    ctx: &GuardContext<'_>,
    out: &mut Vec<Violation>,
    notes: &mut Vec<crate::remedy::Finding>,
    cwd: &Path,
) {
    let Some((sub, _)) = git_subcommand(args) else {
        return;
    };
    if GIT_BUILTINS.contains(&sub) || expands(sub) {
        return;
    }
    // Where the line leaves Git's configuration and location to the
    // command's own words, the Git runner reader follows its launchers
    // (`env -i`, `env -u`, `exec -c`, `arch -e`) as they act; a word it
    // finds no alias for there names none.
    if let Some(starts) = alias_starts(moved, branches.config_changed, cwd) {
        if matches!(runners::runs_alias(args, moved.tokens, &starts), Ok(false)) {
            return;
        }
    }
    match expand_alias(args, sub, moved, ctx, 0, branches.config_changed) {
        Ok(expansions) => {
            for expanded in expansions {
                check_git(&expanded, branches, moved, ctx, out, notes, 1, cwd);
            }
        }
        Err(why) => out.extend(
            Unclassified::Alias(format!(
                "`git {sub}` may be an alias the guard cannot resolve ({why})"
            ))
            .violation(ctx.policy, None),
        ),
    }
}

/// The directories an unread program word's command starts in, before its
/// launchers, when nothing else on the line changes Git's configuration or
/// location: no earlier configuration write, no location or configuration
/// variable set on the line and a known directory. `None` otherwise.
fn alias_starts(moved: &Moves<'_>, config_changed: bool, cwd: &Path) -> Option<Vec<PathBuf>> {
    if config_changed
        || moved.location_unknown
        || moved.config_write.is_some()
        || moved.line_env
        || moved.git_config_var
        || moved.vars.is_some_and(|vars| {
            vars.keys()
                .any(|name| git_variable(name) || configuration_variable(name))
        })
    {
        return None;
    }
    let Cwd::Paths(paths) = &moved.cwd else {
        return None;
    };
    Some(
        paths
            .iter()
            .map(|path| integrity_shell_path(path, cwd))
            .collect(),
    )
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)] // Ordered checks share the parsed command and its exact cwd.
fn check_git(
    args: &[String],
    branches: &mut BranchTracker,
    moved: &Moves<'_>,
    ctx: &GuardContext<'_>,
    out: &mut Vec<Violation>,
    notes: &mut Vec<crate::remedy::Finding>,
    depth: usize,
    cwd: &Path,
) {
    check_authority(args, moved, cwd, ctx, out, &branches.planned);
    add_unique(&mut branches.planned, planned_worktrees(moved.tokens, cwd));
    let policy = ctx.policy;

    // Global-flag pass, ahead of the subcommand: hook-path override (`git -c
    // core.hooksPath=…` or `git --config-env=core.hooksPath=<VAR>`) disarms
    // the client hooks (ADR-0009).
    let (hooks_path_override, _) = scan_git_globals(args);
    if hooks_path_override && policy.hook_integrity.is_active() {
        out.push(hook_integrity_violation(
            policy.hook_integrity,
            "a git global flag (`-c`/`--config-env` core.hooksPath=…) overrides the hook path for this command"
                .to_string(),
        ));
        return;
    }

    // Classification uncertainty adds its own verdict; it never ends the
    // judgment, so every other applicable rule still runs (R4-1).
    let mut unclassified = unclassifiable_git(args);
    let Some((sub, rest)) = git_subcommand(args) else {
        if let Some(u) = &unclassified {
            out.extend(u.violation(ctx.policy, None));
        }
        branches.head_may_move = true;
        return;
    };
    let head_moved_before = branches.head_may_move;
    if sub == "worktree"
        && rest.first().is_some_and(|arg| arg == "repair")
        && !rest
            .iter()
            .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
        && policy.hook_integrity.is_active()
    {
        out.push(hook_integrity_violation(
            policy.hook_integrity,
            "`git worktree repair` rewrites checkout integrity pointers".to_string(),
        ));
    }
    branches.head_may_move |= !discard_readonly_git(sub, rest);
    let config_env = git::config_env_changes_decision(&args[..args.len() - rest.len() - 1]);
    let trigger = moved.transport_env.clone().or_else(|| {
        config_env.then(|| {
            let globals = &args[..args.len() - rest.len() - 1];
            let option = globals
                .iter()
                .find(|arg| arg.starts_with("--config-env"))
                .map_or("--config-env", String::as_str);
            format!("unsupported option {option}")
        })
    });
    if let Some(trigger) = trigger.filter(|_| JUDGED_SUBCOMMANDS.contains(&sub) && sub != "config")
    {
        out.push(Violation::always_blocking(
            "git.policy_authority",
            format!("cannot verify Git configuration after {trigger}"),
            "run the Git operation with the configured environment; the operator changes configuration",
        ));
    }

    // A subcommand that is not a builtin may be an alias: judge what it
    // expands to, as if written literally. One the guard cannot read is
    // unclassifiable.
    if unclassified.is_none() && !GIT_BUILTINS.contains(&sub) {
        match expand_alias(args, sub, moved, ctx, depth, branches.config_changed) {
            Ok(expansions) => {
                for expanded in expansions {
                    // The alias body may be a path writer; judge it as the
                    // literal command (issue 633).
                    out.extend(alias_path_writer_violation(
                        args,
                        &expanded,
                        moved,
                        ctx.policy.hook_integrity,
                        &branches.line,
                        cwd,
                    ));
                    check_git(&expanded, branches, moved, ctx, out, notes, depth + 1, cwd);
                    branches.discard_state_changed |= git_subcommand(&expanded)
                        .is_none_or(|(sub, rest)| !discard_readonly_git(sub, rest));
                }
            }
            Err(why) => {
                unclassified = Some(Unclassified::Alias(format!(
                    "`git {sub}` may be an alias the guard cannot resolve ({why})"
                )));
            }
        }
    }

    // A double-force clean reached through global options, an alias or a
    // retarget deletes worktrees as a plain one does (TSK-216 round 3).
    if sub == "clean" && ctx.policy.hook_integrity.is_active() {
        if let Ok(specs) = compose_targets(args, moved) {
            for spec in specs {
                let dir = spec
                    .as_ref()
                    .map_or_else(|| cwd.to_path_buf(), |s| cwd.join(&s.path));
                if let Some(v) =
                    git_clean_violation(rest, ctx.policy.hook_integrity, &dir, cwd, &branches.line)
                {
                    out.push(v);
                    return;
                }
            }
        }
    }

    // A relative `--file` read from the directories git runs in: `git -C
    // ~/.config/git config --file config alias.x y` writes the user's
    // configuration (review round three); so does a call with no scope
    // option when `GIT_CONFIG` names the file (review round eleven). The
    // plain reading is judged per case below.
    if sub == "config"
        && ctx.policy.hook_integrity.is_active()
        && config_writes_code_key(rest, None, None, None).is_none()
    {
        let targets = compose_targets(args, moved);
        let dirs: Vec<PathBuf> = targets
            .as_ref()
            .map(|specs| {
                specs
                    .iter()
                    .map(|spec| {
                        spec.as_ref()
                            .map_or_else(|| cwd.to_path_buf(), |s| cwd.join(&s.path))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // OS text rule (issue 79): an inherited `GIT_CONFIG` that is not
        // text names a file the guard cannot judge, never no file.
        let inherited_config = match std::env::var("GIT_CONFIG") {
            Ok(value) => Some(value),
            Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(_)) => Some("$GIT_CONFIG".to_string()),
        };
        let variable = git_config_variable(moved, inherited_config);
        // The file a repository-scope write opens, read only for a write
        // that sets a key not known to run nothing. Git takes the git
        // directory from the environment it inherits too, as it takes
        // `GIT_CONFIG` (review round 13); a relative `--file` above is still
        // read from the directories git runs in, which that does not move.
        let located = inherited_locations(|name| std::env::var(name))
            .and_then(|inherited| compose_targets_with(args, moved, &inherited));
        let worktree = parse_options(rest, &GIT_CONFIG_OPTIONS).has_long("--worktree");
        let local = || {
            located
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|specs| local_config_files(specs, cwd, worktree))
        };
        if let Some(found) =
            config_writes_code_key(rest, Some(&dirs), variable.as_deref(), Some(&local))
        {
            out.push(hook_integrity_violation(
                ctx.policy.hook_integrity,
                config_write_message(&found),
            ));
        }
    }

    let judged = judge_target(args, branches, moved, ctx);
    if let Some(u) = &unclassified {
        let known = match u {
            Unclassified::Subcommand(_) | Unclassified::Alias(_) => None,
            Unclassified::Arguments(_) => Some(sub),
        };
        // A subcommand that acts on the branch it runs on can only reach a
        // protected branch through its target, which is judged below; its
        // unknown arguments matter only there. Any other unknown part can
        // name a protected ref from anywhere.
        let acts_on_current = known.is_some_and(|s| CURRENT_BRANCH_SUBCOMMANDS.contains(&s));
        let exposed = !acts_on_current
            || judged.cases.iter().any(|(branch, rules, _, folds)| {
                with_folds(*folds, || rules.branch_is_protected_any_case(branch))
            });
        if exposed {
            let strictest = judged
                .cases
                .iter()
                .filter_map(|(_, rules, _, folds)| with_folds(*folds, || u.violation(rules, known)))
                .max_by_key(|v| severity(v.level));
            out.extend(strictest);
        }
    }
    check_discard(args, sub, rest, moved, branches, ctx, out);
    track_branch_move(
        sub,
        rest,
        &judged.track,
        branches,
        ctx.policy,
        moved.narrows,
    );
    if sub == "config" && !config_only_reads(rest) {
        branches.config_changed = true;
    }
    // A plain checkout only moves HEAD; one that force-creates a branch
    // resets that branch and is judged below.
    if matches!(sub, "checkout" | "switch") && forced_branch_target(sub, rest).is_none() {
        if let Some(why) = &judged.unresolved {
            out.push(Violation::always_blocking(
                "git.policy_authority",
                format!("cannot read target repository policy and root-checkout state: {why}"),
                "use a readable explicit repository before changing it",
            ));
        }
        return;
    }
    // A branch expression is judged as the branch git resolves it to in the
    // targeted repository; one the guard cannot resolve is refused (TSK-216).
    let resolved_rest;
    let rest = match resolve_forced_branch(sub, rest, args, moved, ctx, head_moved_before) {
        Ok(Some(resolved)) => {
            resolved_rest = resolved;
            resolved_rest.as_slice()
        }
        Ok(None) => rest,
        Err(why) => {
            if ctx.policy.local_ref_protection.is_active() && !ctx.integrate_token {
                out.push(Violation::new(
                    "git.local_ref_protection",
                    ctx.policy.local_ref_protection,
                    format!("`git {sub}` would force a branch the guard cannot identify: {why}; it is judged as a protected branch"),
                    crate::remedy::PROTECTED_BRANCH.remedy(),
                ));
            }
            rest
        }
    };

    let mut found: Vec<Violation> = Vec::new();
    for (branch, rules, root, folds) in &judged.cases {
        let _folds = folds.map(super::policy::NonAsciiAliasingScope::set);
        let view = GuardContext {
            policy: rules,
            current_branch: ctx.current_branch,
            integrate_token: ctx.integrate_token,
            pr_base_lookup: ctx.pr_base_lookup,
            dir_target_lookup: ctx.dir_target_lookup,
            alias_lookup: ctx.alias_lookup,
            branch_lookup: ctx.branch_lookup,
            discard_lookup: ctx.discard_lookup,
            root_checkout: ctx.root_checkout,
        };
        let mut case = Vec::new();
        judge_git_sub(sub, rest, branch, &view, &mut case);
        case.extend(root_checkout_case(sub, rest, branch, rules, root.as_ref()));
        for v in case {
            if !found
                .iter()
                .any(|f| f.rule == v.rule && f.message == v.message)
            {
                found.push(v);
            }
        }
    }
    let invocation = GitInvocation {
        args,
        sub,
        rest,
        moved,
    };
    for v in judge_agent_push(&invocation, &judged.cases, cwd, branches.config_changed) {
        if !found
            .iter()
            .any(|f| f.rule == v.rule && f.message == v.message)
        {
            found.push(v);
        }
    }
    if let Some(why) = judged.unresolved {
        notes.push(disclose_unresolved(sub, &why, &mut found));
        if !discard_readonly_git(sub, rest) && !found.iter().any(|v| v.level == PolicyLevel::Block)
        {
            found.push(Violation::always_blocking(
                "git.policy_authority",
                format!("cannot read target repository policy and root-checkout state: {why}"),
                "use a readable explicit repository before changing it",
            ));
        }
    }
    if !found.is_empty() && ctx.dir_target_lookup.is_some() {
        if let Ok(specs) = compose_targets(args, moved) {
            for spec in specs.into_iter().flatten() {
                if let Ok(authority) = super::landed_policy::load(&cwd.join(spec.path)) {
                    for finding in &mut found {
                        finding.message.push_str("; target policy source: ");
                        finding.message.push_str(&authority.source);
                    }
                }
            }
        }
    }
    out.extend(found);
}

/// The root-checkout rule for one case (TSK-165): a commit-creating
/// subcommand run in a root checkout off its root branch. A rebase given a
/// `<branch>` checks that branch out first, so it is judged there.
fn root_checkout_case(
    sub: &str,
    rest: &[String],
    branch: &str,
    rules: &GitPolicy,
    root: Option<&RootCheckout>,
) -> Option<Violation> {
    let on = if sub == "rebase" {
        rebase_branch(rest).unwrap_or(branch)
    } else {
        branch
    };
    crate::root_checkout::guard_violation(sub, rest, on, root?, rules.root_checkout_commits)
}

/// Name an unresolved target on each finding judged as protected, and the
/// note that discloses it (TSK-112).
fn disclose_unresolved(sub: &str, why: &str, found: &mut [Violation]) -> crate::remedy::Finding {
    let note = format!(
        "target unresolved: {why}; the guard cannot prove it is not a protected branch, so it judged it as one"
    );
    for v in found.iter_mut() {
        v.message = format!("{} ({note})", v.message);
        v.remedy = crate::remedy::GUARD_UNRESOLVED.remedy();
    }
    crate::remedy::Finding::new(
        format!("`git {sub}`: {note}"),
        crate::remedy::GUARD_UNRESOLVED.remedy(),
    )
}

/// Follow a branch change the op makes for the rest of the line: a checkout
/// or switch, or a rebase given a `<branch>`, which checks it out first. A
/// move in a retargeted dir moves that dir's branch, not the session's; one
/// the guard cannot place may have moved any repository's; a substituted
/// checkout target is assumed to be protected.
fn track_branch_move(
    sub: &str,
    rest: &[String],
    track: &Track,
    branches: &mut BranchTracker,
    policy: &GitPolicy,
    narrows: bool,
) {
    let target = match sub {
        "checkout" | "switch" => checkout_target(rest).map(|target| {
            if has_substitution(&target) {
                assumed_protected_branch(policy).unwrap_or(target)
            } else {
                target
            }
        }),
        "rebase" => rebase_branch(rest).map(str::to_string),
        _ => None,
    };
    let Some(target) = target else {
        return;
    };
    // A conditional include can depend on the branch.
    branches.config_changed = true;
    match track {
        Track::Places(places) => branches.check_out(places, &target, narrows),
        Track::Unplaced => branches.check_out_anywhere(&target),
    }
}

/// Subcommands whose arguments the guard judges. A substitution in their
/// arguments can change what they do to a branch.
const JUDGED_SUBCOMMANDS: &[&str] = &[
    "commit",
    "merge",
    "cherry-pick",
    "rebase",
    "reset",
    "branch",
    "config",
    "update-ref",
    "symbolic-ref",
    "fast-import",
    "push",
    "checkout",
    "switch",
    "restore",
    "clean",
    "stash",
    "worktree",
];

/// Subcommands that act on the branch checked out where they run. Their
/// arguments cannot move them to another branch. `rebase` is not one: its
/// `<branch>` argument checks that branch out first.
const CURRENT_BRANCH_SUBCOMMANDS: &[&str] = &["commit", "merge", "cherry-pick", "reset"];

/// Which part of a git invocation the guard cannot classify.
enum Unclassified {
    /// A substitution in a global option or the subcommand itself: any git
    /// command may run.
    Subcommand(&'static str),
    /// A substitution in the arguments of a subcommand the guard judges.
    Arguments(&'static str),
    /// An alias the guard cannot resolve; the reason. Any git command may run.
    Alias(String),
}

impl Unclassified {
    /// The verdict under `policy`, for the subcommand `sub` when it is known.
    fn violation(&self, policy: &GitPolicy, sub: Option<&str>) -> Option<Violation> {
        match self {
            Self::Subcommand(place) | Self::Arguments(place) => unclassifiable_violation(
                policy,
                sub,
                &substitution_reason(place),
                &crate::remedy::GUARD_UNCLASSIFIABLE,
            ),
            Self::Alias(reason) => {
                unclassifiable_violation(policy, sub, reason, &crate::remedy::GUARD_ALIAS)
            }
        }
    }
}

/// Why a substitution in `place` makes a git command unclassifiable.
fn substitution_reason(place: &str) -> String {
    format!("a command substitution in {place} decides what this git command does")
}

/// Where a substitution makes a git invocation unclassifiable, if anywhere
/// (TSK-112, R3-1): in a global option or at or before the subcommand, where
/// it can change which command runs; or, for a subcommand the guard judges,
/// anywhere unquoted (word splitting can add arguments) and in any argument
/// other than a quoted message value (`-m`, `--message`). A read-only
/// subcommand's arguments cannot turn it into a mutation.
fn unclassifiable_git(args: &[String]) -> Option<Unclassified> {
    let mut idx = 0;
    let sub = loop {
        let t = args.get(idx)?;
        if has_substitution(t) {
            return Some(Unclassified::Subcommand(
                "a global option or the subcommand",
            ));
        }
        if GLOBAL_VALUE_OPTIONS.contains(&t.as_str()) {
            if args.get(idx + 1).is_some_and(|v| has_substitution(v)) {
                return Some(Unclassified::Subcommand("a global option"));
            }
            idx += 2;
        } else if t.starts_with('-') {
            idx += 1;
        } else {
            break t.as_str();
        }
    };
    if !JUDGED_SUBCOMMANDS.contains(&sub) {
        return None;
    }
    let rest = &args[idx + 1..];
    if rest.iter().any(|a| a.contains(SUBSTITUTED_BARE)) {
        return Some(Unclassified::Arguments(
            "an unquoted position, where word splitting can add arguments",
        ));
    }
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_str();
        let takes_message = a == "-m"
            || a == "--message"
            || (a.starts_with('-') && !a.starts_with("--") && a.ends_with('m'));
        if takes_message {
            i += 2; // the message value may hold a quoted substitution
            continue;
        }
        let message_inline = a.starts_with("--message=") || (a.starts_with("-m") && a.len() > 2);
        if has_substitution(a) && !message_inline {
            return Some(Unclassified::Arguments(
                "an argument other than the message",
            ));
        }
        i += 1;
    }
    None
}

/// The rules an unknown part of a git invocation could break: every branch
/// rule when the subcommand is unknown (`None`), else the rules of `sub`.
fn exposed_rules(sub: Option<&str>, p: &GitPolicy) -> Vec<(&'static str, PolicyLevel)> {
    let all = [
        ("git.commit_to_protected", p.commit_to_protected),
        ("git.merge_to_protected", p.merge_to_protected),
        ("git.push_to_protected", p.push_to_protected),
        ("git.force_push_protected", p.force_push_protected),
        ("git.delete_protected", p.delete_protected),
        ("git.hard_reset_protected", p.hard_reset_protected),
        ("git.local_ref_protection", p.local_ref_protection),
        ("git.hook_integrity", p.hook_integrity),
        ("git.discard_uncommitted", p.discard_uncommitted),
    ];
    let names: &[&str] = match sub {
        None => return all.to_vec(),
        Some("commit") => &["git.commit_to_protected"],
        Some("merge" | "cherry-pick") => &["git.merge_to_protected"],
        Some("rebase") => &["git.hard_reset_protected"],
        Some("reset") => &["git.hard_reset_protected", "git.discard_uncommitted"],
        Some("push") => &[
            "git.push_to_protected",
            "git.force_push_protected",
            "git.delete_protected",
        ],
        Some("branch") => &[
            "git.delete_protected",
            "git.local_ref_protection",
            "git.discard_uncommitted",
        ],
        Some("config") => &["git.hook_integrity"],
        Some("checkout" | "switch") => &[
            "git.local_ref_protection",
            "git.commit_to_protected",
            "git.discard_uncommitted",
        ],
        Some("restore" | "clean" | "stash" | "worktree") => &["git.discard_uncommitted"],
        Some(_) => &["git.local_ref_protection", "git.delete_protected"],
    };
    all.into_iter()
        .filter(|(name, _)| names.contains(name))
        .collect()
}

/// Order policy levels by strictness.
fn severity(level: PolicyLevel) -> u8 {
    match level {
        PolicyLevel::Block => 2,
        PolicyLevel::Warn => 1,
        PolicyLevel::Allow | PolicyLevel::Off => 0,
    }
}

/// The verdict for a git invocation the guard cannot classify: the strictest
/// of the rules its unknown part could break, under `policy` (charter §6.1:
/// unknown ref-writers deny). `None` when every such rule is off or allows.
fn unclassifiable_violation(
    policy: &GitPolicy,
    sub: Option<&str>,
    reason: &str,
    remedy: &'static crate::remedy::Clearing,
) -> Option<Violation> {
    // The strictest level; on a tie, the first rule listed.
    let (rule, level) = exposed_rules(sub, policy)
        .into_iter()
        .filter(|(_, level)| level.is_active())
        .rev()
        .max_by_key(|(_, level)| severity(*level))?;
    Some(Violation::new(
        rule,
        level,
        format!(
            "command unresolved: {reason}, so the guard cannot prove it leaves protected branches alone"
        ),
        remedy.remedy(),
    ))
}

/// Git's builtin commands (`git --list-cmds=builtins`, Git 2.53). Git runs a
/// builtin even when an alias of the same name exists, so only another name
/// is looked up as an alias.
pub(crate) const GIT_BUILTINS: &[&str] = &[
    "add",
    "am",
    "annotate",
    "apply",
    "archive",
    "backfill",
    "bisect",
    "blame",
    "branch",
    "bugreport",
    "bundle",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "checkout",
    "checkout--worker",
    "checkout-index",
    "cherry",
    "cherry-pick",
    "clean",
    "clone",
    "column",
    "commit",
    "commit-graph",
    "commit-tree",
    "config",
    "count-objects",
    "credential",
    "credential-cache",
    "credential-cache--daemon",
    "credential-store",
    "describe",
    "diagnose",
    "diff",
    "diff-files",
    "diff-index",
    "diff-pairs",
    "diff-tree",
    "difftool",
    "fast-export",
    "fast-import",
    "fetch",
    "fetch-pack",
    "fmt-merge-msg",
    "for-each-ref",
    "for-each-repo",
    "format-patch",
    "fsck",
    "fsck-objects",
    "fsmonitor--daemon",
    "gc",
    "get-tar-commit-id",
    "grep",
    "hash-object",
    "help",
    "hook",
    "index-pack",
    "init",
    "init-db",
    "interpret-trailers",
    "last-modified",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "mailinfo",
    "mailsplit",
    "maintenance",
    "merge",
    "merge-base",
    "merge-file",
    "merge-index",
    "merge-ours",
    "merge-recursive",
    "merge-recursive-ours",
    "merge-recursive-theirs",
    "merge-subtree",
    "merge-tree",
    "mktag",
    "mktree",
    "multi-pack-index",
    "mv",
    "name-rev",
    "notes",
    "pack-objects",
    "pack-redundant",
    "pack-refs",
    "patch-id",
    "pickaxe",
    "prune",
    "prune-packed",
    "pull",
    "push",
    "range-diff",
    "read-tree",
    "rebase",
    "receive-pack",
    "reflog",
    "refs",
    "remote",
    "remote-ext",
    "remote-fd",
    "repack",
    "replace",
    "replay",
    "repo",
    "rerere",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "send-pack",
    "shortlog",
    "show",
    "show-branch",
    "show-index",
    "show-ref",
    "sparse-checkout",
    "stage",
    "stash",
    "status",
    "stripspace",
    "submodule--helper",
    "switch",
    "symbolic-ref",
    "tag",
    "unpack-file",
    "unpack-objects",
    "update-index",
    "update-ref",
    "update-server-info",
    "upload-archive",
    "upload-archive--writer",
    "upload-pack",
    "var",
    "verify-commit",
    "verify-pack",
    "verify-tag",
    "version",
    "whatchanged",
    "worktree",
    "write-tree",
];

/// How deep an alias may expand into further aliases before the guard stops.
const MAX_ALIAS_DEPTH: usize = 8;

/// Expand `sub`, a subcommand that is not a builtin, through the alias it
/// names in every repository the op could target (TSK-112). Each result is
/// the op's argument vector with the alias replaced by its expansion, the way
/// git prepends it; a name that is no alias adds nothing. `Err` names why the
/// alias cannot be read: an unresolved target, configuration the reader
/// cannot see, a `!` shell alias, one that starts with an option, a chain
/// deeper than [`MAX_ALIAS_DEPTH`], or a failed lookup.
fn expand_alias(
    args: &[String],
    sub: &str,
    moved: &Moves<'_>,
    ctx: &GuardContext<'_>,
    depth: usize,
    config_changed: bool,
) -> Result<Vec<Vec<String>>, String> {
    if depth >= MAX_ALIAS_DEPTH {
        return Err("an alias chain deeper than the guard follows".to_string());
    }
    let lookup = ctx
        .alias_lookup
        .ok_or_else(|| "no alias reader".to_string())?;
    if let Some(trigger) = &moved.transport_env {
        return Err(format!("the line changes {trigger}"));
    }
    if let Some(trigger) = &moved.config_write {
        return Err(trigger.clone());
    }
    if config_changed {
        return Err(
            "an earlier command in the line writes git configuration or moves a branch".to_string(),
        );
    }
    let at = git_subcommand(args).map_or(args.len(), |(_, rest)| args.len() - rest.len() - 1);
    let mut config = Vec::new();
    let mut idx = 0;
    while idx < at {
        let t = args[idx].as_str();
        if t == "--config-env" || t.starts_with("--config-env=") {
            return Err("`--config-env` sets configuration from the environment".to_string());
        }
        if t == "-c" {
            config.extend(args.get(idx + 1).cloned());
            idx += 2;
        } else if GLOBAL_VALUE_OPTIONS.contains(&t) {
            idx += 2;
        } else {
            idx += 1;
        }
    }
    let specs = compose_targets(args, moved)?;
    // The environment the command's launchers leave Git, in which the
    // admission reading found the alias (TSK-1456).
    let environment = runners::alias_environment(moved.tokens)?;
    let mut expansions: Vec<Vec<String>> = Vec::new();
    for spec in &specs {
        let query = AliasQuery {
            target: spec.as_ref().map(|s| Retarget {
                path: &s.path,
                git_dir: s.git_dir,
            }),
            config: &config,
            environment: &environment,
            name: sub,
        };
        let value = match lookup(&query) {
            AliasAnswer::NotAlias => continue,
            AliasAnswer::Unreadable(why) => return Err(why),
            AliasAnswer::Expansion(value) => value,
        };
        if value.starts_with('!') {
            return Err("a `!` shell alias".to_string());
        }
        let words =
            split_alias(&value).ok_or_else(|| "an alias value git cannot split".to_string())?;
        match words.first() {
            None => return Err("an empty alias".to_string()),
            Some(first) if first.starts_with('-') => {
                return Err("an alias that starts with an option".to_string())
            }
            Some(_) => {}
        }
        let mut expanded = args[..at].to_vec();
        expanded.extend(words);
        expanded.extend_from_slice(&args[at + 1..]);
        if !expansions.contains(&expanded) {
            expansions.push(expanded);
        }
    }
    Ok(expansions)
}

/// Split an alias value into words as git's `split_cmdline` does: on
/// whitespace, with single and double quotes grouping and a backslash
/// escaping the next character outside single quotes. `None` for an
/// unterminated quote or a trailing backslash.
pub(crate) fn split_alias(value: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => word.push(c),
            (_, '\\') => {
                word.push(chars.next()?);
                in_word = true;
            }
            (Some(_), _) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            }
            // Git's sane_ctype blanks exclude vertical tab and form feed.
            (None, ' ' | '\t' | '\n' | '\r') => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, _) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// Where a branch move in the judged op happens.
enum Track {
    /// At each of these places (`None` is the session repository).
    Places(Vec<Option<String>>),
    /// Somewhere the guard could not resolve.
    Unplaced,
}

/// A branch a git op is judged on, the policy it is judged by, the root
/// checkout it runs in, if it runs in one, and whether that repository's git
/// directory folds names (`None` for the session repository, whose decision
/// is already in force; TSK-381 SF-5).
type Case<'p> = (
    String,
    Cow<'p, GitPolicy>,
    Option<RootCheckout>,
    Option<bool>,
);

/// Run `judge` under `folds`, a repository's own non-ASCII aliasing decision
/// (`None` keeps the decision in force).
fn with_folds<T>(folds: Option<bool>, judge: impl FnOnce() -> T) -> T {
    let _scope = folds.map(super::policy::NonAsciiAliasingScope::set);
    judge()
}

/// The cases a git op is judged against.
struct Judged<'p> {
    track: Track,
    cases: Vec<Case<'p>>,
    /// Set when the target could not be resolved; the cases then assume a
    /// protected branch.
    unresolved: Option<String>,
}

/// Decide which repository a git op targets (TSK-112).
///
/// When every directory the shell could run the op in resolves to a readable
/// repository, the op is judged against each of them, by that repository's
/// branch and its own policy, and blocks if any of them is protected.
/// Otherwise the target is unresolved: mutation refuses independently of the
/// session policy, and the op is also judged as if it ran on a
/// protected branch under the session policy, so a mutation blocks, and the
/// verdict says why and how to make the target resolvable.
fn judge_target<'p>(
    args: &[String],
    branches: &BranchTracker,
    moved: &Moves<'_>,
    ctx: &GuardContext<'p>,
) -> Judged<'p> {
    let resolved = compose_targets(args, moved).and_then(|specs| {
        let mut cases: Vec<Case<'p>> = Vec::new();
        for spec in &specs {
            match spec {
                None => cases.extend(branches.session().iter().map(|b| {
                    (
                        b.clone(),
                        Cow::Borrowed(ctx.policy),
                        ctx.root_checkout.cloned(),
                        None,
                    )
                })),
                Some(spec) => cases.extend(
                    resolve_target(spec, branches, ctx)
                        .ok_or_else(|| format!("no readable repository at `{}`", spec.path))?,
                ),
            }
        }
        // A branch an unplaced checkout moved may be checked out here too.
        let moved: Vec<_> = cases
            .iter()
            .flat_map(|(_, rules, root, folds)| {
                branches
                    .anywhere()
                    .iter()
                    .map(move |b| (b.clone(), rules.clone(), root.clone(), *folds))
            })
            .collect();
        cases.extend(moved);
        let places = specs
            .iter()
            .map(|spec| spec.as_ref().map(|s| s.path.clone()))
            .collect();
        Ok((Track::Places(places), cases))
    });
    match resolved {
        Ok((track, cases)) => Judged {
            track,
            cases,
            unresolved: None,
        },
        Err(why) => {
            let branch = assumed_protected_branch(ctx.policy)
                .or_else(|| branches.session().first().cloned())
                .unwrap_or_default();
            Judged {
                track: Track::Unplaced,
                // An unresolved target may fold names: fail closed.
                cases: vec![(branch, Cow::Borrowed(ctx.policy), None, Some(true))],
                unresolved: Some(why),
            }
        }
    }
}

/// A branch name the policy protects, to judge an unresolved target by.
fn assumed_protected_branch(policy: &GitPolicy) -> Option<String> {
    policy
        .protected_branches
        .iter()
        .map(|p| p.replace(['*', '?'], "x"))
        .find(|b| policy.branch_is_protected_any_case(b))
}

/// An owned [`Retarget`].
#[derive(PartialEq, Eq)]
struct TargetSpec {
    path: String,
    git_dir: bool,
}

/// Compose every repository location a git op could target: each directory
/// the shell could be in, then each `-C` in order, then the git dir
/// (`--git-dir`, else a `GIT_DIR` in the op's launcher environment), which git
/// reads relative to the `-C` directory. `None` in the result is the session's
/// own working directory. `Err` names what could not be resolved.
fn compose_targets(args: &[String], moved: &Moves<'_>) -> Result<Vec<Option<TargetSpec>>, String> {
    compose_targets_with(args, moved, &[])
}

/// The git location variables set in the environment git inherits, here
/// the hook's own, as `(name, value)` pairs, read through `var`.
///
/// OS text rule (issue 79): a variable set to a value that is not text
/// moves git somewhere the guard cannot read, so it leaves the location
/// unresolved; only an unset variable is absent.
fn inherited_locations(
    var: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<Vec<(&'static str, String)>, String> {
    let mut found = Vec::new();
    for name in GIT_LOCATION_VARS {
        match var(name) {
            Ok(value) if value.is_empty() => {}
            Ok(value) => found.push((*name, value)),
            Err(std::env::VarError::NotPresent) => {}
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(format!(
                    "`{name}` in the environment the hook runs in, which is not text"
                ))
            }
        }
    }
    Ok(found)
}

/// The directories the command's launchers move to before Git starts, such
/// as `env -C DIR` behind `nice`, in order; they come before Git's own `-C`
/// options. A launcher whose directory the guard cannot be sure of is an
/// error; an `env` in first place is refused by [`launcher_env`] before
/// this is read (TSK-1456).
fn launched_directories(
    tokens: &[String],
    vars: &HashMap<String, Val>,
) -> Result<Vec<String>, String> {
    let (launched_to, uncertain) = launcher_effects(tokens);
    if let Some(why) = uncertain {
        return Err(why);
    }
    launched_to
        .iter()
        .map(|dir| expand_word(dir, vars))
        .collect()
}

/// [`compose_targets`] for git that also inherits `inherited`: an inherited
/// `GIT_DIR` is the git dir unless the op names one, and an inherited
/// `GIT_COMMON_DIR` or `GIT_WORK_TREE` leaves the location unresolved, as
/// it does on the command (TSK-242 review round 13).
fn compose_targets_with(
    args: &[String],
    moved: &Moves<'_>,
    inherited: &[(&str, String)],
) -> Result<Vec<Option<TargetSpec>>, String> {
    let no_vars = HashMap::new();
    let vars = moved.vars.unwrap_or(&no_vars);
    if moved.location_unknown {
        return Err(
            "a git location variable (`GIT_DIR`, `GIT_COMMON_DIR`, `GIT_WORK_TREE`) set where the guard cannot scope it".to_string(),
        );
    }
    if let Some(name) = GIT_LOCATION_VARS.iter().find(|v| vars.contains_key(**v)) {
        return Err(format!("`{name}` set earlier in the line"));
    }
    let mut git_dir: Option<String> = None;
    for (name, value) in inherited {
        if *name == "GIT_DIR" {
            git_dir = Some(value.clone());
        } else {
            return Err(format!("`{name}` in the environment the hook runs in"));
        }
    }
    for (name, value) in launcher_env(moved.tokens)? {
        match name.as_str() {
            "GIT_DIR" => git_dir = Some(expand_word(&value, vars)?),
            "GIT_COMMON_DIR" | "GIT_WORK_TREE" => {
                return Err(format!("`{name}` in the command's environment"))
            }
            _ => {}
        }
    }
    let mut dash_c = launched_directories(moved.tokens, vars)?;
    let mut idx = 0;
    while idx < args.len() {
        let t = args[idx].as_str();
        let value = || {
            args.get(idx + 1)
                .ok_or_else(|| format!("`{t}` without a value"))
        };
        match t {
            "-C" => {
                dash_c.push(expand_word(value()?, vars)?);
                idx += 2;
            }
            "--git-dir" => {
                git_dir = Some(expand_word(value()?, vars)?);
                idx += 2;
            }
            t if GLOBAL_VALUE_OPTIONS.contains(&t) => idx += 2,
            _ => {
                if let Some(v) = t.strip_prefix("--git-dir=") {
                    git_dir = Some(expand_word(v, vars)?);
                } else if !t.starts_with('-') {
                    break; // the subcommand
                }
                idx += 1;
            }
        }
    }
    // A base the -C chain or git dir does not make irrelevant must be known.
    let bases: Vec<Option<String>> = match &moved.cwd {
        Cwd::Paths(paths) => paths.iter().cloned().map(Some).collect(),
        Cwd::Unknown(_) => vec![None],
    };
    let mut specs: Vec<Option<TargetSpec>> = Vec::new();
    for base in bases {
        let mut dir = base;
        for next in &dash_c {
            dir = match dir {
                Some(d) => Some(join_path(&d, next)),
                None if host_absolute(next) => Some(host_path(next)),
                None => None,
            };
        }
        let spec = match (&git_dir, dir) {
            (Some(g), Some(d)) => Some(TargetSpec {
                path: join_path(&d, g),
                git_dir: true,
            }),
            (Some(g), None) if host_absolute(g) => Some(TargetSpec {
                path: host_path(g),
                git_dir: true,
            }),
            (None, Some(d)) if d.is_empty() => None,
            (None, Some(d)) => Some(TargetSpec {
                path: d,
                git_dir: false,
            }),
            (_, None) => {
                return Err(match &moved.cwd {
                    Cwd::Unknown(why) => why.clone(),
                    Cwd::Paths(_) => "the working directory".to_string(),
                })
            }
        };
        if !specs.contains(&spec) {
            specs.push(spec);
        }
    }
    Ok(specs)
}

fn lookup(spec: &Retarget<'_>, ctx: &GuardContext<'_>) -> Option<TargetRepo> {
    ctx.dir_target_lookup.and_then(|resolver| resolver(spec))
}

/// The branch and policy pairs a resolved target is judged by: each branch
/// an earlier move in the line may have left there, where the branch the
/// resolver read stands for no move, under the target's own policy (the
/// session's when it is the session repository). `None` when the resolver
/// cannot read it.
fn resolve_target<'p>(
    spec: &TargetSpec,
    branches: &BranchTracker,
    ctx: &GuardContext<'p>,
) -> Option<Vec<Case<'p>>> {
    let repo = lookup(
        &Retarget {
            path: &spec.path,
            git_dir: spec.git_dir,
        },
        ctx,
    )?;
    let rules = repo.policy.map_or(Cow::Borrowed(ctx.policy), Cow::Owned);
    Some(
        branches
            .in_dir(&spec.path)
            .into_iter()
            .map(|b| {
                (
                    b.unwrap_or_else(|| repo.branch.clone()),
                    rules.clone(),
                    repo.root.clone(),
                    Some(repo.case_insensitive),
                )
            })
            .collect(),
    )
}

/// Judge one git subcommand on `branch` under `ctx.policy`.
#[allow(clippy::too_many_lines)]
fn judge_git_sub(
    sub: &str,
    rest: &[String],
    branch: &str,
    ctx: &GuardContext<'_>,
    out: &mut Vec<Violation>,
) {
    let policy = ctx.policy;
    match sub {
        "commit" => {
            if policy.commit_to_protected.is_active()
                && policy.branch_is_protected_any_case(branch)
                && !ctx.integrate_token
            {
                out.push(Violation::new(
                    "git.commit_to_protected",
                    policy.commit_to_protected,
                    format!("`git {sub}` would create commits on protected branch '{branch}'"),
                    crate::remedy::PROTECTED_BRANCH.remedy(),
                ));
            }
            maybe_no_verify(sub, rest, branch, policy, out);
        }
        "merge" | "cherry-pick" => {
            // Merges and cherry-picks land commits on the target — governed by
            // `merge_to_protected` (ADR-0007). The integrate gate token is the
            // one sanctioned local path; the human override is NOT honored here
            // (the Claude layer never trusts a claim of humanity).
            if policy.merge_to_protected.is_active()
                && policy.branch_is_protected_any_case(branch)
                && !ctx.integrate_token
            {
                out.push(Violation::new(
                    "git.merge_to_protected",
                    policy.merge_to_protected,
                    format!("`git {sub}` would land a commit on protected branch '{branch}'"),
                    crate::remedy::PROTECTED_BRANCH.remedy(),
                ));
            }
            maybe_no_verify(sub, rest, branch, policy, out);
        }
        "rebase" => {
            // `git rebase <upstream> <branch>` checks `<branch>` out first and
            // rewrites it, not the branch the command starts on.
            let branch = rebase_branch(rest).unwrap_or(branch);
            if policy.hard_reset_protected.is_active()
                && policy.branch_is_protected_any_case(branch)
            {
                out.push(Violation::new(
                    "git.hard_reset_protected",
                    policy.hard_reset_protected,
                    format!("`git rebase` rewrites history on protected branch '{branch}'"),
                    crate::remedy::PROTECTED_REWRITE.remedy(),
                ));
            }
        }
        "reset" => {
            if policy.hard_reset_protected.is_active()
                && policy.branch_is_protected_any_case(branch)
                && parse_options(rest, &GIT_RESET_OPTIONS).has_long("--hard")
            {
                out.push(Violation::new(
                    "git.hard_reset_protected",
                    policy.hard_reset_protected,
                    format!("`git reset --hard` on protected branch '{branch}'"),
                    crate::remedy::PROTECTED_REWRITE.remedy(),
                ));
            }
        }
        "branch" => {
            if requests_branch_delete(rest) && policy.delete_protected.is_active() {
                for target in branch_operands(rest)
                    .into_iter()
                    .filter(|t| policy.branch_is_protected_any_case(t))
                {
                    out.push(Violation::new(
                        "git.delete_protected",
                        policy.delete_protected,
                        format!("`git branch` would delete protected branch '{target}'"),
                        crate::remedy::PROTECTED_DELETE.remedy(),
                    ));
                }
            } else if let Some(target) = forced_branch_target(sub, rest) {
                if policy.branch_is_protected_any_case(target) {
                    push_protected_move(sub, target, ctx, out);
                }
            }
        }
        "checkout" | "switch" | "worktree" => {
            if let Some(target) = forced_branch_target(sub, rest) {
                if policy.branch_is_protected_any_case(target) {
                    push_protected_move(sub, target, ctx, out);
                }
            }
        }
        "config" => {
            // Hook-path manipulation via config (`git config core.hooksPath …`
            // / `--unset core.hooksPath`) disarms the client hooks. Every read
            // (`git config core.hooksPath`, `--get`, `--list`) stays allowed.
            if let Some(finding) = checkout_config_write(rest, policy.hook_integrity) {
                out.push(finding);
            } else if policy.hook_integrity.is_active() && config_writes_hooks_path(rest) {
                out.push(hook_integrity_violation(
                    policy.hook_integrity,
                    "`git config` would write core.hooksPath, which changes where git looks for hooks".to_string(),
                ));
            } else if policy.hook_integrity.is_active() {
                if let Some(found) = config_writes_code_key(rest, None, None, None) {
                    out.push(hook_integrity_violation(
                        policy.hook_integrity,
                        config_write_message(&found),
                    ));
                }
            }
        }
        "update-ref" => check_update_ref(rest, ctx, out),
        "symbolic-ref" => check_symbolic_ref(rest, ctx, out),
        "fast-import" => {
            // A bulk history import can write any ref, including a protected
            // branch, and its stream is opaque to the guard — treat it
            // conservatively (charter §6.1: unknown ref-writers deny).
            if policy.local_ref_protection.is_active() && !ctx.integrate_token {
                out.push(Violation::new(
                    "git.local_ref_protection",
                    policy.local_ref_protection,
                    "`git fast-import` can rewrite any ref, including protected branches"
                        .to_string(),
                    crate::remedy::PROTECTED_BRANCH.remedy(),
                ));
            }
        }
        "push" => check_push(rest, branch, ctx, out),
        _ => {}
    }
}

/// Scan the git global flags that precede the subcommand for a hook-path
/// override (`-c core.hooksPath=…`, or `--config-env core.hooksPath=<VAR>` /
/// `--config-env=core.hooksPath=<VAR>` — the value comes from an env var, but
/// the override is the same) and a retarget (`-C <dir>` / `--git-dir <dir>` /
/// `--git-dir=<dir>`). Returns `(hook_path_override, retarget_dir)`.
fn scan_git_globals(args: &[String]) -> (bool, Option<String>) {
    let mut hooks_path = false;
    let mut retarget: Option<String> = None;
    let mut idx = 0;
    while idx < args.len() {
        let t = args[idx].as_str();
        match t {
            "-c" | "--config-env" => {
                if args.get(idx + 1).is_some_and(|v| mentions_hooks_path(v)) {
                    hooks_path = true;
                }
                idx += 2;
            }
            t if GLOBAL_VALUE_OPTIONS.contains(&t) => {
                if (t == "-C" || t == "--git-dir") && retarget.is_none() {
                    retarget = args.get(idx + 1).cloned();
                }
                idx += 2;
            }
            _ => {
                if let Some(v) = t.strip_prefix("--config-env=") {
                    if mentions_hooks_path(v) {
                        hooks_path = true;
                    }
                    idx += 1;
                } else if let Some(v) = t.strip_prefix("--git-dir=") {
                    if retarget.is_none() {
                        retarget = Some(v.to_string());
                    }
                    idx += 1;
                } else if t.starts_with('-') {
                    idx += 1;
                } else {
                    break; // the subcommand
                }
            }
        }
    }
    (hooks_path, retarget)
}

/// `true` when a `git config` invocation can write `core.hooksPath`: a set,
/// add, replace or unset whose operands name the key (a value naming it
/// counts too, so an alias body that rewrites the hook path is caught), a
/// remove or rename of the `core` section, or an interactive edit. Reads —
/// `--get*`, `--list`, the `get`/`list` subcommands, and a bare
/// `git config core.hooksPath` — are allowed whatever scope, file or display
/// options accompany them.
fn config_writes_hooks_path(rest: &[String]) -> bool {
    let parsed = parse_options(rest, &GIT_CONFIG_OPTIONS);
    let any_long = |names: &[&str]| names.iter().any(|name| parsed.has_long(name));
    // Git 2.46+ names the mode as a subcommand word; a config key always
    // contains a dot, so a key never reads as one.
    let subcommand = parsed.operands.first().copied().filter(|word| {
        matches!(
            *word,
            "get" | "set" | "unset" | "list" | "edit" | "rename-section" | "remove-section"
        )
    });
    let operands = &parsed.operands[usize::from(subcommand.is_some())..];
    let names_hooks_path = operands.iter().any(|o| mentions_hooks_path(o));

    if parsed.has_short(&['e']) || any_long(&["--edit"]) || subcommand == Some("edit") {
        return true;
    }
    if any_long(&["--rename-section", "--remove-section"])
        || matches!(subcommand, Some("rename-section" | "remove-section"))
    {
        return names_hooks_path || operands.iter().any(|o| o.eq_ignore_ascii_case("core"));
    }
    let read_mode = parsed.has_short(&['l'])
        || any_long(&[
            "--get",
            "--get-all",
            "--get-regexp",
            "--get-urlmatch",
            "--get-color",
            "--get-colorbool",
            "--list",
        ])
        || matches!(subcommand, Some("get" | "list"));
    let key_write = any_long(&[
        "--add",
        "--append",
        "--replace-all",
        "--unset",
        "--unset-all",
    ]) || matches!(subcommand, Some("set" | "unset"))
        || (!read_mode && operands.len() >= 2);
    key_write && names_hooks_path
}

fn rsync_removes_source(flag: &str) -> bool {
    flag.starts_with("--")
        && flag.len() > 2
        && ["--remove-source-files", "--remove-sent-files"]
            .iter()
            .any(|full| full.starts_with(flag))
}

pub(crate) fn xargs_git_write(cmd: &str, args: &[String], level: PolicyLevel) -> Option<Violation> {
    if launcher_name(cmd) != "xargs" || !level.is_active() {
        return None;
    }
    let tail = xargs_command(args)?;
    let replaced = args[..args.len() - tail.len()].iter().any(|word| {
        if word.starts_with("--") {
            let name = word.split('=').next().unwrap_or(word);
            name.len() > 2 && "--replace".starts_with(name)
        } else {
            word.starts_with('-') && word.contains(['I', 'J', 'i'])
        }
    });
    let (program, args) = strip_launchers(tail)?;
    let args = runners::arguments(program, args)?;
    // Appended stdin words can also be options, such as branch -D or reset
    // --hard. These verbs remain guarded even with an existing path operand.
    let guarded = git_subcommand(&args).is_none_or(|(verb, rest)| match verb {
        "grep" => replaced || !runners::closed_grep_options(rest),
        "branch" | "reset" | "config" | "worktree" | "update-ref" | "symbolic-ref" | "push"
        | "clean" | "checkout" | "switch" | "restore" | "rm" | "mv" | "commit" | "merge"
        | "cherry-pick" | "rebase" | "bisect" | "submodule" | "fast-import" | "clone" | "init"
        | "fetch" | "pull" | "stash" => true,
        _ => expands(verb) || runners::command_options(verb) || !GIT_BUILTINS.contains(&verb),
    });
    guarded.then(|| hook_integrity_violation(level,
        "xargs supplies operands to a guarded Git command from input that the guard cannot prove; run the complete Git command directly".into()))
}

/// Editor scripts can switch files regardless of the initial file operand.
/// Their language is not interpreted by either shell hook.
pub(crate) fn unread_editor_script(
    cmd: &str,
    args: &[String],
    level: PolicyLevel,
) -> Option<Violation> {
    if !level.is_active() {
        return None;
    }
    let unread = match cmd {
        "ed" | "ex" => true,
        "vim" | "vi" | "nvim" | "view" | "rview" | "rvim" => args.iter().any(|arg| {
            arg == "--headless"
                || arg == "--cmd"
                || arg.starts_with("--cmd=")
                || (arg.starts_with('-')
                    && !arg.starts_with("--")
                    && arg[1..].contains(['e', 'E', 's', 'S', 'c']))
        }),
        "emacs" => args
            .iter()
            .any(|arg| arg == "--batch" || arg == "--eval" || arg.starts_with("--eval=")),
        _ => false,
    };
    unread.then(|| hook_integrity_violation(level,
        format!("cannot prove the files an unread `{cmd}` editor script writes; use an explicit file-edit tool")))
}

/// Shared by both shell hooks. Scope and file options cannot make a
/// persistent discovery change safe; a read or a transient `-c` is unchanged.
pub(crate) fn checkout_config_write(rest: &[String], level: PolicyLevel) -> Option<Violation> {
    if !level.is_active() {
        return None;
    }
    let parsed = parse_options(rest, &GIT_CONFIG_OPTIONS);
    let mode = parsed.operands.first().copied().unwrap_or_default();
    if config_only_reads(rest)
        && (parsed.has_short(&['l'])
            || [
                "--get",
                "--get-all",
                "--get-regexp",
                "--get-urlmatch",
                "--get-color",
                "--get-colorbool",
                "--list",
            ]
            .iter()
            .any(|flag| parsed.has_long(flag))
            || matches!(mode, "get" | "list"))
    {
        return None;
    }
    let key = parsed
        .operands
        .get(usize::from(matches!(mode, "set" | "unset" | "get")));
    if key.is_some_and(|key| key.contains(['{', '}', '*', '?', '[', ']'])) {
        return Some(hook_integrity_violation(
            level,
            "cannot inspect an expanded Git config key; pass a literal key".into(),
        ));
    }
    if config_only_reads(rest) {
        return None;
    }
    let parsed = parse_options(rest, &GIT_CONFIG_OPTIONS);
    let mode = parsed.operands.first().copied().unwrap_or_default();
    let edit = parsed.has_short(&['e']) || parsed.has_long("--edit") || mode == "edit";
    let section = parsed.has_long("--rename-section")
        || parsed.has_long("--remove-section")
        || matches!(mode, "rename-section" | "remove-section");
    if edit
        || (section
            && parsed.operands.iter().any(|word| {
                word.eq_ignore_ascii_case("core")
                    || word.eq_ignore_ascii_case("extensions")
                    || expands(word)
            }))
    {
        return Some(hook_integrity_violation(level,
            "`git config` can rewrite repository discovery settings through an editor or section change".into()));
    }
    let key = parsed
        .operands
        .get(usize::from(matches!(mode, "set" | "unset")))?;
    if expands(key) {
        return Some(hook_integrity_violation(level, format!(
            "cannot inspect persistent config key `{key}`; it may change repository or worktree discovery"
        )));
    }
    if !git::relocates_checkout(key) {
        return None;
    }
    Some(hook_integrity_violation(
        level,
        format!("`git config` would write `{key}`, which changes repository or worktree discovery"),
    ))
}

/// Where a `git config --file` path sits, as [`config_file_scope`] judges it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileScope {
    /// A file git reads at user or system scope by its known name.
    User,
    /// A repository's own configuration: the `config` or `config.worktree`
    /// of a git directory, or a `.gitmodules` or `.lfsconfig`.
    Repository,
    /// Any other file. git may read it for every repository: the system
    /// file of another install prefix (`/opt/homebrew/etc/gitconfig`), a
    /// file the user's configuration includes, or one `GIT_CONFIG_GLOBAL` or
    /// `GIT_CONFIG_SYSTEM` names (review round eleven).
    Other,
    /// A relative path judged without the directory git runs in; the pass
    /// that knows the directory decides it.
    Undecided,
}

/// Where a `git config --file` path sits. The user's and the system's files
/// by name, `~/.gitconfig`, `$XDG_CONFIG_HOME/git/config` (by default
/// `~/.config/git/config`), `/etc/gitconfig` and the files
/// `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` name, spelled with `~`,
/// `$HOME` or an absolute path, are [`FileScope::User`]; so is a relative
/// path that is exactly `.gitconfig` or `.config/git/config`, and one that
/// climbs with `..`. A path filled in at run time is [`FileScope::Other`].
/// Only a repository's own
/// configuration, judged through its symbolic links, is
/// [`FileScope::Repository`]: git reads the system file under whatever
/// prefix it was built with, and the files a configuration includes, so a
/// list of user and system files always misses one (review round eleven,
/// the same shape as the key list of round ten). With the directories git
/// runs in, `dirs`, a relative path is read from each of them (review round
/// three); an empty `dirs` means the directory is unknown.
fn config_file_scope(file: &str, dirs: Option<&[PathBuf]>) -> FileScope {
    let file = file.replace('\\', "/");
    let home = crate::portable_path::user_home();
    // OS text rule (issue 79): a home that is not text is not spelled into
    // the path; the `~` or `$HOME` word stays, which reads as `Other`.
    let expanded = match home.as_deref().and_then(Path::to_str) {
        Some(home) => {
            if file == "~" || file == "$HOME" || file == "${HOME}" {
                home.to_string()
            } else if let Some(rest) = file
                .strip_prefix("~/")
                .or_else(|| file.strip_prefix("$HOME/"))
                .or_else(|| file.strip_prefix("${HOME}/"))
            {
                format!("{}/{rest}", home.trim_end_matches('/'))
            } else {
                file.clone()
            }
        }
        None => file.clone(),
    };
    if expanded.contains(['$', '`']) || expanded.starts_with('~') {
        return FileScope::Other;
    }
    let mut user_paths = vec![PathBuf::from("/etc/gitconfig")];
    if let Some(home) = &home {
        user_paths.push(home.join(".gitconfig"));
        user_paths.push(home.join(".config/git/config"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        user_paths.push(PathBuf::from(xdg).join("git/config"));
    }
    for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        if let Some(path) = std::env::var_os(name).filter(|p| !p.is_empty()) {
            user_paths.push(PathBuf::from(path));
        }
    }
    // The user files compare as text. One whose path is not text never
    // equals a path that is, and every path judged below is text.
    let mut user: Vec<String> = user_paths
        .iter()
        .filter_map(|p| p.to_str())
        .map(|p| lexical(p).to_lowercase())
        .collect();
    user.extend(
        user_paths
            .iter()
            .filter_map(|p| real(p))
            .filter_map(|p| p.to_str().map(str::to_lowercase)),
    );
    let scope_of = |path: &Path| {
        // OS text rule (issue 79): a path that is not text, as written or
        // through its links, is not shown to be a repository's own file.
        let Some(path) = path.to_str() else {
            return FileScope::Other;
        };
        // A link the guard cannot follow (a broken one, which git creates
        // the file behind) is not shown to be a repository's own file.
        // Any other failure (a `.git` file in place of a directory, where
        // git cannot write either) is judged by the path as written.
        let real = match super::edit_guard::normalized(Path::new(path), true) {
            Ok(real) => real,
            Err(_)
                if std::fs::symlink_metadata(path)
                    .is_ok_and(|meta| meta.file_type().is_symlink()) =>
            {
                return FileScope::Other;
            }
            Err(_) => PathBuf::from(lexical(path)),
        };
        let Some(real_text) = real.to_str() else {
            return FileScope::Other;
        };
        let is_user = user.contains(&lexical(path).to_lowercase())
            || user.contains(&real_text.to_lowercase());
        if is_user {
            FileScope::User
        } else if repository_config_file(&real, true) == Some(true) {
            // A git directory the guard cannot read is not shown to be one.
            FileScope::Repository
        } else {
            FileScope::Other
        }
    };
    // A drive path is as absolute as a rooted one (review round 14).
    if host_absolute(&expanded) {
        return scope_of(Path::new(&expanded));
    }
    let trimmed = expanded.trim_start_matches("./");
    if trimmed.split('/').any(|part| part == "..")
        || matches!(
            lexical(trimmed).to_lowercase().as_str(),
            ".gitconfig" | ".config/git/config"
        )
    {
        return FileScope::User;
    }
    // Without the directory, only the name can show a repository's file.
    let named_repository =
        repository_config_file(Path::new(&lexical(trimmed)), false) == Some(true);
    match dirs {
        Some(dirs) if !dirs.is_empty() => dirs
            .iter()
            .map(|dir| scope_of(&dir.join(trimmed)))
            .max_by_key(|scope| match scope {
                FileScope::User => 3,
                FileScope::Other | FileScope::Undecided => 2,
                FileScope::Repository => 1,
            })
            .unwrap_or(FileScope::Other),
        _ if named_repository => FileScope::Repository,
        None => FileScope::Undecided,
        Some(_) => FileScope::Other,
    }
}

/// A path with `.` and `..` resolved by its text.
fn lexical(text: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if text.starts_with('/') {
        format!("/{joined}")
    } else {
        joined
    }
}

/// A path through its symbolic links, one component at a time, with a
/// missing remainder kept as written; `None` when a link cannot be followed.
fn real(path: &Path) -> Option<PathBuf> {
    super::edit_guard::normalized(path, true).ok()
}

/// Whether `path` is a repository's own configuration, which git reads only
/// for that repository: a `.gitmodules`, a `.lfsconfig` (which only Git LFS
/// reads, for the repository it sits in), or a `config` or `config.worktree`
/// in a git directory. A git directory is one named `.git` (with its
/// `worktrees/<name>` and `modules/...` directories), or one holding `HEAD`
/// beside `objects` or `commondir`, as a bare repository does; that one is
/// read from the disk only with `on_disk`. Names compare without case, as
/// on the case-insensitive file systems git runs on. `None` when the disk
/// cannot answer: each caller reads that as the answer that refuses.
fn repository_config_file(path: &Path, on_disk: bool) -> Option<bool> {
    // OS text rule (issue 79): the names compare as text. A name that is
    // not text is none of the ASCII names below, as its bytes are not.
    let text = |part: &std::ffi::OsStr| part.to_str().map(str::to_lowercase);
    let name = path.file_name().and_then(text);
    if matches!(name.as_deref(), Some(".gitmodules" | ".lfsconfig")) {
        return Some(true);
    }
    if !matches!(name.as_deref(), Some("config" | "config.worktree")) {
        return Some(false);
    }
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let parts: Vec<Option<String>> = dir.components().map(|c| text(c.as_os_str())).collect();
    let is = |part: &Option<String>, name: &str| part.as_deref() == Some(name);
    if let Some(at) = parts.iter().rposition(|part| is(part, ".git")) {
        let inner = &parts[at + 1..];
        if inner.is_empty()
            || (inner.len() == 2 && is(&inner[0], "worktrees"))
            || inner.first().is_some_and(|part| is(part, "modules"))
        {
            return Some(true);
        }
    }
    if !on_disk {
        return Some(false);
    }
    // Kept strict: an entry whose type cannot be read leaves the answer
    // unknown, never a "no".
    let kind = |name: &str, want_dir: bool| crate::absence::is_kind(&dir.join(name), want_dir);
    Some(kind("HEAD", false)? && (kind("objects", true)? || kind("commondir", false)?))
}

/// Where a `git config` write that [`config_writes_code_key`] judged lands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ConfigPlace {
    /// `--global`, `--system`, or a file git reads at that scope by name.
    UserOrSystem,
    /// A file outside a repository's own configuration, by its spelling.
    File(String),
    /// The repository configuration a default, `--local` or `--worktree`
    /// write opens, which leads through a symbolic link to the second file
    /// (review round twelve).
    Linked(String, String),
    /// The repository configuration of a call whose repository the guard
    /// cannot locate, and why.
    Unlocated(String),
}

/// The repository configuration a `git config` write with no `--file`,
/// `--blob`, `--global` or `--system` opens: the `config` file of the git
/// directory it selects, which is the common directory's, and with
/// `--worktree` also the `config.worktree` of the worktree's own git
/// directory. `targets` are the places [`compose_targets`] read from `-C`,
/// `--git-dir` and `GIT_DIR`, relative to `cwd`; a git directory named
/// outright that the guard cannot open is judged by its path, and a
/// directory outside any repository opens nothing, since git refuses the
/// write there.
fn local_config_files(
    targets: &[Option<TargetSpec>],
    cwd: &Path,
    worktree: bool,
) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for spec in targets {
        let (path, git_dir) = spec.as_ref().map_or((cwd.to_path_buf(), false), |s| {
            (cwd.join(&s.path), s.git_dir)
        });
        let repo = if git_dir {
            git2::Repository::open_ext(
                &path,
                git2::RepositoryOpenFlags::NO_SEARCH,
                std::iter::empty::<&std::ffi::OsStr>(),
            )
        } else {
            git2::Repository::discover(&path)
        };
        let (own, common) = match repo {
            Ok(repo) => (repo.path().to_path_buf(), repo.commondir().to_path_buf()),
            // A named git directory the guard cannot open has no file to
            // read through its links, and a `.git` in its name proves
            // nothing (TSK-242 review round 14).
            Err(_) if git_dir => {
                return Err(format!(
                    "the git directory `{}`, which the guard cannot open",
                    path.display()
                ))
            }
            Err(_) => continue,
        };
        files.push(common.join("config"));
        if worktree {
            files.push(own.join("config.worktree"));
        }
    }
    files.dedup();
    Ok(files)
}

/// What [`config_writes_code_key`] found: the key, the section a rename
/// makes, or `--edit`; the value it is set to; what that setting can do
/// (`None` for an edit or a rename); and where it lands.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigWrite {
    found: String,
    value: String,
    kind: Option<ConfigKind>,
    place: ConfigPlace,
}

/// The file a `git config` call with no scope option writes when
/// `GIT_CONFIG` names one: set on the call, earlier on the line, or in the
/// session's environment (`inherited`). A line that mentions the variable
/// without a value the guard can read gives `$GIT_CONFIG`, which is judged
/// as a file filled in at run time.
fn git_config_variable(moved: &Moves<'_>, inherited: Option<String>) -> Option<String> {
    if let Some((_, value)) = leading_env_assignments(moved.tokens)
        .into_iter()
        .rev()
        .find(|(name, _)| *name == "GIT_CONFIG")
    {
        return Some(value.to_string());
    }
    if let Some(Val::Known(value)) = moved.vars.and_then(|vars| vars.get("GIT_CONFIG")) {
        return Some(value.clone());
    }
    if moved.git_config_var {
        return Some("$GIT_CONFIG".to_string());
    }
    inherited.filter(|value| !value.is_empty())
}

/// The key a `git config` invocation sets that is not known to be safe
/// ([`git::config_kind`]), the section a rename makes unsafe, or an
/// interactive edit, when the write lands outside a repository's own
/// configuration: `--global`, `--system`, or a `--file`, `--blob` or
/// `GIT_CONFIG` file that [`config_file_scope`] does not show to be a
/// repository's. Repository scope, unsets and every read stay allowed.
/// Every repository reads the user and system scopes, so a key git runs
/// later, or one the guard does not know, refuses there (review round ten);
/// git reads its system file under any install prefix and the files a
/// configuration includes, so only a repository's own file is known to be
/// read for that repository alone (review round eleven). A default,
/// `--local` or `--worktree` write is judged by the file it opens, which
/// `local` resolves ([`local_config_files`]) only once the setting is known
/// to need it: git follows a symbolic link there, so a repository whose
/// `config` links to the user's file takes the setting for every repository
/// (review round twelve). `variable` is the file `GIT_CONFIG` names
/// ([`git_config_variable`]).
fn config_writes_code_key(
    rest: &[String],
    dirs: Option<&[PathBuf]>,
    variable: Option<&str>,
    local: Option<&dyn Fn() -> Result<Vec<PathBuf>, String>>,
) -> Option<ConfigWrite> {
    let parsed = parse_options(rest, &GIT_CONFIG_OPTIONS);
    let any_long = |names: &[&str]| names.iter().any(|name| parsed.has_long(name));
    if config_only_reads(rest) {
        return None;
    }
    let files = parsed.values_of('f', "--file");
    let blobs = parsed.values_of('\0', "--blob");
    let named_scope = any_long(&["--global", "--system", "--local", "--worktree"]);
    let mut place = None;
    if any_long(&["--global", "--system"]) {
        place = Some(ConfigPlace::UserOrSystem);
    }
    let unscoped = files.is_empty() && blobs.is_empty() && !named_scope;
    let judged = files
        .iter()
        .copied()
        .chain(variable.filter(|_| unscoped))
        .map(|file| (file, config_file_scope(file, dirs)));
    for (file, scope) in judged {
        match scope {
            FileScope::User => place = Some(ConfigPlace::UserOrSystem),
            FileScope::Other if place.is_none() => {
                place = Some(ConfigPlace::File(file.to_string()));
            }
            _ => {}
        }
    }
    // git cannot write a blob; one named on a write is judged as the
    // file it is not shown to be.
    if let Some(blob) = blobs.first().filter(|_| place.is_none()) {
        place = Some(ConfigPlace::File((*blob).to_string()));
    }
    let subcommand = parsed.operands.first().copied().filter(|word| {
        matches!(
            *word,
            "get" | "set" | "unset" | "list" | "edit" | "rename-section" | "remove-section"
        )
    });
    let operands = &parsed.operands[usize::from(subcommand.is_some())..];
    // What the write sets that is not known to run nothing: an edit, a
    // section renamed into one whose keys run code (`harmless` to `alias`),
    // or a key. Unsets and removals set nothing.
    let (found, value, kind) =
        if parsed.has_short(&['e']) || any_long(&["--edit"]) || subcommand == Some("edit") {
            ("--edit", "", None)
        } else if any_long(&["--rename-section"]) || subcommand == Some("rename-section") {
            let new = operands
                .get(1)
                .filter(|new| !git::config_section_is_safe(new))?;
            (*new, "", None)
        } else if any_long(&["--unset", "--unset-all", "--remove-section"])
            || matches!(subcommand, Some("unset" | "remove-section"))
        {
            return None;
        } else {
            let key = operands.first()?;
            let value = operands.get(1).copied().unwrap_or_default();
            let kind = git::config_kind(key, value);
            if kind == ConfigKind::Safe {
                return None;
            }
            (*key, value, Some(kind))
        };
    // A default, `--local` or `--worktree` write opens the repository's own
    // file, and git follows a symbolic link there: judged through it, the
    // file may be the user's or another one every repository reads (review
    // round twelve). It is read only for a setting that can run code.
    let repository_scope =
        files.is_empty() && blobs.is_empty() && !any_long(&["--global", "--system"]);
    if place.is_none() && repository_scope {
        place = match local.map(|resolve| resolve()) {
            Some(Ok(paths)) => paths.iter().find_map(|path| {
                // OS text rule (issue 79): a configuration path that is not
                // text is not shown to be the repository's own file.
                let Some(text) = path.to_str() else {
                    return Some(ConfigPlace::File(path.display().to_string()));
                };
                (config_file_scope(text, None) != FileScope::Repository).then(|| {
                    let link = std::fs::symlink_metadata(path)
                        .is_ok_and(|meta| meta.file_type().is_symlink());
                    if !link {
                        return ConfigPlace::File(text.to_string());
                    }
                    let real = real(path).map_or_else(
                        || "a link the guard cannot follow".to_string(),
                        |real| format!("`{}`", real.display()),
                    );
                    ConfigPlace::Linked(text.to_string(), real)
                })
            }),
            Some(Err(why)) => Some(ConfigPlace::Unlocated(why)),
            None => None,
        };
    }
    Some(ConfigWrite {
        found: found.to_string(),
        value: value.to_string(),
        kind,
        place: place?,
    })
}

/// Why a write that [`config_writes_code_key`] found refuses, built from
/// what it judged: the setting, its value, what that value does, and where
/// it lands.
fn config_write_message(write: &ConfigWrite) -> String {
    let place = match &write.place {
        ConfigPlace::UserOrSystem => "the user or system configuration".to_string(),
        ConfigPlace::File(file) => format!(
            "`{file}`, which is not a repository's own configuration and may be one git reads for every repository (another install's system file, an included file, or one `GIT_CONFIG_GLOBAL` names)"
        ),
        ConfigPlace::Linked(file, real) => format!(
            "`{file}`, the repository configuration it opens, which is a symbolic link to {real}, not a repository's own configuration, so git writes the setting where every repository may read it"
        ),
        ConfigPlace::Unlocated(why) => format!(
            "the configuration of a repository the guard cannot locate ({why}), which may be a symbolic link to a file every repository reads"
        ),
    };
    let remedy = match &write.place {
        ConfigPlace::Linked(..) => {
            "Replace the link with the repository's own file, or ask the operator to set it"
        }
        ConfigPlace::Unlocated(_) => {
            "Run it with the repository named literally (`git -C <path>`), or ask the operator to set it"
        }
        _ => "Set it with `--local` for this repository, or ask the operator to set it",
    };
    let ConfigWrite {
        found, value, kind, ..
    } = write;
    let why = match kind {
        None if found == "--edit" => format!(
            "`git config --edit` would open {place}, where a setting can make a later git command run a program the guards never see"
        ),
        None => format!(
            "`git config` would rename a section to `{found}` in {place}, and settings in that section can make a later git command run a program the guards never see"
        ),
        Some(ConfigKind::Command) if found.to_lowercase().starts_with("include") => format!(
            "`git config` would set `{found}` in {place}; that pulls the settings of `{value}` into later git commands, out of the guards' sight"
        ),
        Some(ConfigKind::Command) if found.to_lowercase().starts_with("alias.") => format!(
            "`git config` would set `{found}` in {place}; that defines a git command for later sessions, and a `!` value makes it run a program the guards never see"
        ),
        Some(ConfigKind::Command) => format!(
            "`git config` would set `{found}` to `{value}` in {place}; a later git command runs that value as a program the guards never see"
        ),
        Some(_) => format!(
            "`git config` would set `{found}` to `{value}` in {place}; the guard does not know that setting to run nothing, and such a setting can make a later git command run a program the guards never see"
        ),
    };
    format!("{why}. {remedy}")
}

/// Does this `git config` invocation only read? A get, list or single-name
/// query does; anything that sets, unsets, edits or renames, and any form
/// the guard does not recognize, counts as a write.
fn config_only_reads(rest: &[String]) -> bool {
    let parsed = parse_options(rest, &GIT_CONFIG_OPTIONS);
    let any_long = |names: &[&str]| names.iter().any(|name| parsed.has_long(name));
    let subcommand = parsed.operands.first().copied().filter(|word| {
        matches!(
            *word,
            "get" | "set" | "unset" | "list" | "edit" | "rename-section" | "remove-section"
        )
    });
    let writes = parsed.has_short(&['e'])
        || any_long(&[
            "--edit",
            "--rename-section",
            "--remove-section",
            "--add",
            "--append",
            "--replace-all",
            "--unset",
            "--unset-all",
        ])
        || matches!(
            subcommand,
            Some("set" | "unset" | "edit" | "rename-section" | "remove-section")
        );
    if writes {
        return false;
    }
    let read_mode = parsed.has_short(&['l'])
        || any_long(&[
            "--get",
            "--get-all",
            "--get-regexp",
            "--get-urlmatch",
            "--get-color",
            "--get-colorbool",
            "--list",
        ])
        || matches!(subcommand, Some("get" | "list"));
    read_mode || (subcommand.is_none() && parsed.operands.len() <= 1)
}

/// Guard `git update-ref` (ADR-0009). Two vectors: (1) a direct write to a
/// protected `refs/heads/*` — a local move outside the sanctioned path; (2) a
/// write to `refs/remotes/*/<protected>` — poisoning the remote-tracking ref
/// the reference-transaction plane consults as its sync oracle. Deletions of a
/// protected ref route to `delete_protected`.
fn check_update_ref(rest: &[String], ctx: &GuardContext<'_>, out: &mut Vec<Violation>) {
    let policy = ctx.policy;
    // One parse feeds every question here, so an option value is never read as
    // a flag: in `git update-ref -m --stdin <ref> <new>` the `--stdin` is the
    // reason text, not stdin mode.
    let parsed = parse_options(rest, &GIT_UPDATE_REF_OPTIONS);
    let deleting = parsed.has_short(&['d']) || parsed.has_long("--delete");
    // `--stdin` carries the refs out-of-band; block conservatively.
    if parsed.has_long("--stdin") {
        if policy.local_ref_protection.is_active() && !ctx.integrate_token {
            out.push(Violation::new(
                "git.local_ref_protection",
                policy.local_ref_protection,
                "`git update-ref --stdin` updates refs from an opaque stream that may touch protected branches".to_string(),
                crate::remedy::PROTECTED_BRANCH.remedy(),
            ));
        }
        return;
    }
    let Some(refname) = parsed.operands.first().copied() else {
        return;
    };

    // The fetched registry is what issue and CI verify against (R-10, R-11);
    // only a real, non-forced fetch may move it.
    if strip_ref_prefix(refname, "refs/remotes/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(_, branch)| branch == crate::ids::REGISTRY_BRANCH)
    {
        out.push(registry_violation(format!(
            "`git update-ref` writes the fetched registry `{refname}`; only a non-forced fetch moves it (R-11)"
        )));
        return;
    }

    if let Some(branch) = protected_component_of_remote_ref(refname, policy) {
        if policy.local_ref_protection.is_active() {
            out.push(Violation::new(
                "git.local_ref_protection",
                policy.local_ref_protection,
                format!("`git update-ref` writes the remote-tracking ref for protected branch '{branch}' — the reference-transaction sync oracle must not be agent-set"),
                crate::remedy::REMOTE_TRACKING_REF.remedy(),
            ));
        }
        return;
    }

    if let Some(branch) = strip_ref_prefix(refname, "refs/heads/") {
        if !policy.branch_is_protected_any_case(branch) {
            return;
        }
        if deleting {
            if policy.delete_protected.is_active() && !ctx.integrate_token {
                out.push(Violation::new(
                    "git.delete_protected",
                    policy.delete_protected,
                    format!("`git update-ref -d` deletes protected branch '{branch}'"),
                    crate::remedy::PROTECTED_DELETE.remedy(),
                ));
            }
        } else if policy.local_ref_protection.is_active() && !ctx.integrate_token {
            out.push(Violation::new(
                "git.local_ref_protection",
                policy.local_ref_protection,
                format!("`git update-ref` moves protected branch '{branch}' outside the sanctioned path"),
                crate::remedy::PROTECTED_BRANCH.remedy(),
            ));
        }
    }
}

/// When `refname` is `refs/remotes/<remote>/<branch>` and `<branch>` is
/// protected, return the branch; else `None`.
fn protected_component_of_remote_ref<'a>(refname: &'a str, policy: &GitPolicy) -> Option<&'a str> {
    let rest = strip_ref_prefix(refname, "refs/remotes/")?;
    // rest is `<remote>/<branch...>`; the branch is everything after the first
    // path component.
    let (_remote, branch) = rest.split_once('/')?;
    policy
        .branch_is_protected_any_case(branch)
        .then_some(branch)
}

/// Guard `git symbolic-ref` writes (`git symbolic-ref <name> <target>`) that
/// point a ref at, or repoint, a protected branch. The read form (a single
/// argument) is allowed.
fn check_symbolic_ref(rest: &[String], ctx: &GuardContext<'_>, out: &mut Vec<Violation>) {
    let policy = ctx.policy;
    if !policy.local_ref_protection.is_active() || ctx.integrate_token {
        return;
    }
    let positionals: Vec<&str> = rest
        .iter()
        .filter(|t| !t.starts_with('-'))
        .map(String::as_str)
        .collect();
    // A write needs a value (2+ positionals). Flag when either the ref being
    // set or its target names a protected branch.
    if positionals.len() >= 2 {
        let touches_protected = positionals.iter().any(|p| {
            let name = strip_ref_prefix(p, "refs/heads/").unwrap_or(p);
            policy.branch_is_protected_any_case(name)
        });
        if touches_protected {
            out.push(Violation::new(
                "git.local_ref_protection",
                policy.local_ref_protection,
                "`git symbolic-ref` repoints a protected branch ref".to_string(),
                crate::remedy::PROTECTED_BRANCH.remedy(),
            ));
        }
    }
}

/// The branch a forcing command sets to a new commit, as written: a `git
/// branch` forced create (`-f`/`--force`, whatever formatting flags such as
/// `-v` sit beside it) or forced rename or copy onto it (`-M`, `-C`, or
/// `-m`/`-c` with `--force`), a `git checkout -B <name>`, and a `git switch
/// -C|--force-create <name>`, long options abbreviated as git accepts them.
/// These rewrite the ref outside the sanctioned path, as `git update-ref
/// refs/heads/<protected>` does. A rename or copy without force fails in
/// git when the branch exists, so it can only create the branch. The
/// listing, upstream and description forms move no ref, and `-a`/`-r` with
/// a name make git refuse.
fn forced_branch_target<'a>(sub: &str, rest: &'a [String]) -> Option<&'a str> {
    match sub {
        "branch" => {
            if requests_branch_delete(rest) {
                return None;
            }
            let parsed = parse_options(rest, &GIT_BRANCH_OPTIONS);
            let force = parsed.has_short(&['f', 'M', 'C']) || parsed.has_long("--force");
            if !force {
                return None;
            }
            let operands = &parsed.operands;
            if parsed.has_short(&['m', 'M', 'c', 'C'])
                || parsed.has_long("--move")
                || parsed.has_long("--copy")
            {
                // `-M <new>` renames the current branch; `-M <old> <new>`
                // names both.
                return operands.get(1).or_else(|| operands.first()).copied();
            }
            let other_mode = parsed.has_short(&['u', 'l', 'a', 'r'])
                || [
                    "--set-upstream-to",
                    "--unset-upstream",
                    "--edit-description",
                    "--list",
                    "--all",
                    "--remotes",
                    "--show-current",
                    "--contains",
                    "--no-contains",
                    "--merged",
                    "--no-merged",
                    "--points-at",
                ]
                .iter()
                .any(|name| parsed.has_long(name));
            if other_mode {
                None
            } else {
                operands.first().copied()
            }
        }
        "checkout" => parse_options(rest, &GIT_CHECKOUT_OPTIONS)
            .values_of('B', "")
            .last()
            .copied(),
        "switch" => parse_options(rest, &GIT_SWITCH_OPTIONS)
            .values_of('C', "--force-create")
            .last()
            .copied(),
        "worktree" => {
            if rest.first().map(String::as_str) != Some("add") {
                return None;
            }
            parse_options(&rest[1..], &GIT_WORKTREE_ADD_OPTIONS)
                .values_of('B', "")
                .last()
                .copied()
        }
        _ => None,
    }
}

/// `git worktree add` (git-worktree(1)), for the branch `-B` resets.
const GIT_WORKTREE_ADD_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('b', Arity::Value),
        ('B', Arity::Value),
        ('f', Arity::Flag),
        ('d', Arity::Flag),
        ('q', Arity::Flag),
    ],
    long: &[
        ("--force", Arity::Flag),
        ("--detach", Arity::Flag),
        ("--checkout", Arity::Flag),
        ("--no-checkout", Arity::Flag),
        ("--lock", Arity::Flag),
        ("--reason", Arity::Value),
        ("--orphan", Arity::Flag),
        ("--track", Arity::Flag),
        ("--no-track", Arity::Flag),
        ("--guess-remote", Arity::Flag),
        ("--no-guess-remote", Arity::Flag),
        ("--relative-paths", Arity::Flag),
        ("--no-relative-paths", Arity::Flag),
        ("--quiet", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git switch` (git-switch(1)), for the branch `-C`/`--force-create`
/// resets. Its long options take any unambiguous prefix (`--force-c`).
const GIT_SWITCH_OPTIONS: OptionSpec = OptionSpec {
    short: &[('c', Arity::Value), ('C', Arity::Value)],
    long: &[
        ("--create", Arity::Value),
        ("--force-create", Arity::Value),
        ("--orphan", Arity::Value),
        ("--conflict", Arity::Value),
        ("--track", Arity::AttachedValue),
        ("--no-track", Arity::Flag),
        ("--recurse-submodules", Arity::AttachedValue),
        ("--no-recurse-submodules", Arity::Flag),
        ("--detach", Arity::Flag),
        ("--guess", Arity::Flag),
        ("--no-guess", Arity::Flag),
        ("--force", Arity::Flag),
        ("--discard-changes", Arity::Flag),
        ("--merge", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--progress", Arity::Flag),
        ("--no-progress", Arity::Flag),
        ("--ignore-other-worktrees", Arity::Flag),
        ("--overwrite-ignore", Arity::Flag),
        ("--no-overwrite-ignore", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git checkout` (git-checkout(1)), for the branch `-B` resets.
const GIT_CHECKOUT_OPTIONS: OptionSpec = OptionSpec {
    short: &[('b', Arity::Value), ('B', Arity::Value)],
    long: &[
        ("--orphan", Arity::Value),
        ("--conflict", Arity::Value),
        ("--pathspec-from-file", Arity::Value),
        ("--track", Arity::AttachedValue),
        ("--no-track", Arity::Flag),
        ("--recurse-submodules", Arity::AttachedValue),
        ("--no-recurse-submodules", Arity::Flag),
        ("--detach", Arity::Flag),
        ("--guess", Arity::Flag),
        ("--no-guess", Arity::Flag),
        ("--force", Arity::Flag),
        ("--merge", Arity::Flag),
        ("--patch", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--progress", Arity::Flag),
        ("--no-progress", Arity::Flag),
        ("--ours", Arity::Flag),
        ("--theirs", Arity::Flag),
        ("--overlay", Arity::Flag),
        ("--no-overlay", Arity::Flag),
        ("--ignore-skip-worktree-bits", Arity::Flag),
        ("--ignore-other-worktrees", Arity::Flag),
        ("--overwrite-ignore", Arity::Flag),
        ("--no-overwrite-ignore", Arity::Flag),
        ("--pathspec-file-nul", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// Whether git expands `name` before using it as a branch name: `@{-N}`,
/// `<branch>@{upstream}` and the other `@` forms, and `-` for the previous
/// branch. A plain name is the branch it names, and `refs/heads/main` or
/// `origin/main` create branches with those names, so they are not
/// rewritten.
fn needs_branch_resolution(name: &str) -> bool {
    name == "-" || name.contains('@')
}

/// Resolve the branch a forcing command names, when git would expand it,
/// in each repository the command targets. `Ok(None)` when nothing needs
/// resolving; `Ok(Some(rest))` with the expression replaced by the branch
/// git would change; `Err` when it cannot be resolved with certainty.
fn resolve_forced_branch(
    sub: &str,
    rest: &[String],
    args: &[String],
    moved: &Moves<'_>,
    ctx: &GuardContext<'_>,
    head_moved_before: bool,
) -> Result<Option<Vec<String>>, String> {
    let Some(name) = forced_branch_target(sub, rest).filter(|n| needs_branch_resolution(n)) else {
        return Ok(None);
    };
    // What `@{-1}` or `@{upstream}` names depends on what ran before it on
    // the line; the guard reads the repository as it is now (TSK-216).
    if head_moved_before {
        return Err(format!(
            "an earlier git command on this line may change what `{name}` names"
        ));
    }
    let lookup = ctx
        .branch_lookup
        .ok_or_else(|| format!("cannot resolve the branch expression `{name}`"))?;
    let specs = compose_targets(args, moved)?;
    let mut resolved: Option<String> = None;
    for spec in &specs {
        let target = spec.as_ref().map(|s| Retarget {
            path: &s.path,
            git_dir: s.git_dir,
        });
        let branch = lookup(target.as_ref(), name)
            .map_err(|why| format!("cannot resolve the branch expression `{name}`: {why}"))?;
        match &resolved {
            Some(other) if *other != branch => {
                return Err(format!(
                    "the branch expression `{name}` names different branches in the targeted repositories"
                ));
            }
            _ => resolved = Some(branch),
        }
    }
    let Some(branch) = resolved else {
        return Ok(None);
    };
    // Replace the expression inside the token that carries it, attached or
    // on its own.
    let at = name.as_ptr() as usize;
    Ok(Some(
        rest.iter()
            .map(|token| {
                let start = token.as_ptr() as usize;
                if (start..start + token.len()).contains(&at) {
                    let offset = at - start;
                    format!(
                        "{}{branch}{}",
                        &token[..offset],
                        &token[offset + name.len()..]
                    )
                } else {
                    token.clone()
                }
            })
            .collect(),
    ))
}

fn push_protected_move(sub: &str, target: &str, ctx: &GuardContext<'_>, out: &mut Vec<Violation>) {
    let policy = ctx.policy;
    if policy.local_ref_protection.is_active() && !ctx.integrate_token {
        out.push(Violation::new(
            "git.local_ref_protection",
            policy.local_ref_protection,
            format!("`git {sub}` would force protected branch '{target}' to a new commit outside the sanctioned path"),
            crate::remedy::PROTECTED_BRANCH.remedy(),
        ));
    }
}

/// The registry rule (SPC-013 R-8): `codeflow/registry` only grows. It
/// always blocks, whatever the policy levels say.
fn registry_violation(message: String) -> Violation {
    Violation::always_blocking(
        "registry.append_only",
        message,
        "issue ids with `codeflow task|epic|spec new`; a maintainer repairs damage with `codeflow ids restore <id>...`",
    )
}

/// Refuse a push that could remove or rewrite registry history: a delete, a
/// force (including `--mirror` and a forced wildcard or `--all`), or a push
/// that skips the pre-push range check with `--no-verify`.
fn check_registry_push(push: &PushIntent, rest: &[String], out: &mut Vec<Violation>) {
    let registry = crate::ids::REGISTRY_BRANCH;
    let named = |list: &[String]| list.iter().any(|target| target == registry);
    if named(&push.deletions) || (push.mirror && push.touches_all_branches) {
        out.push(registry_violation(format!(
            "`git push` could delete `{registry}`; the registry only grows (R-8)"
        )));
    }
    let reaches = named(&push.updates) || push.touches_all_branches;
    if reaches && push.force {
        out.push(registry_violation(format!(
            "force push reaches `{registry}`; the registry only grows (R-8)"
        )));
    }
    if named(&push.updates) && has_no_verify("push", rest) {
        out.push(registry_violation(format!(
            "`--no-verify` skips the pre-push range check of `{registry}` (R-8)"
        )));
    }
}

/// The rule that refuses an agent push of a line or the default branch
/// (TSK-1479 AC-15).
pub(crate) const AGENT_PUSH_RULE: &str = "git.agent_push_refused_branches";

/// What an agent does instead of pushing a refused branch.
const AGENT_PUSH_REMEDY: &str = "push a work branch and open a pull request; the operator pushes the default branch and the lines `git.agent_push_refused_branches` names, and a project changes that list on its default branch";

/// Refuse an agent push that updates or deletes a branch agents never push
/// ([`GitPolicy::agent_push_refusal`]), whatever credential Git uses. A
/// push that reaches every branch (`--all`, `--branches`, `--mirror`, a
/// wildcard) can reach the default branch, so it is refused too. Always
/// blocking: the list is the setting, and the floor has none.
fn check_agent_push(push: &PushIntent, policy: &GitPolicy, out: &mut Vec<Violation>) {
    if push.touches_all_branches {
        out.push(Violation::always_blocking(
            AGENT_PUSH_RULE,
            "a push of every branch (`--all`, `--branches`, `--mirror` or a wildcard) can reach branches agents never push".to_string(),
            AGENT_PUSH_REMEDY,
        ));
        return;
    }
    for (verb, list) in [("update", &push.updates), ("delete", &push.deletions)] {
        for target in list {
            // An empty destination is the matching refspec `:` or an
            // unnamed current branch; either can reach any branch.
            if target.is_empty() {
                out.push(agent_push_unread("a `git push` with no named destination"));
                continue;
            }
            // Git resolves a destination outside `refs/` against the
            // remote's refs, so `heads/<name>` can update `refs/heads/<name>`.
            let mut names = std::iter::once(target.as_str()).chain(target.strip_prefix("heads/"));
            if let Some(entry) = names.find_map(|name| policy.agent_push_refusal(name)) {
                out.push(Violation::always_blocking(
                    AGENT_PUSH_RULE,
                    format!(
                        "`git push` would {verb} '{target}', which matches `{entry}`; agents never push it"
                    ),
                    AGENT_PUSH_REMEDY,
                ));
            }
        }
    }
}

/// One git invocation as git-guard's walker parsed it: the words after the
/// program, the subcommand and its arguments, and what the line around it
/// moved (directories, assignments).
struct GitInvocation<'a, 'm> {
    args: &'a [String],
    sub: &'a str,
    rest: &'a [String],
    moved: &'a Moves<'m>,
}

/// TSK-1479 AC-15: the refusals of an agent push of a branch agents never
/// push, for one git invocation already parsed, judged on each case (branch
/// and policy) of the repositories it may run in. This is the one judgement
/// both guards apply: git-guard's `check_git` among its other rules, and
/// exec-guard alone through [`agent_push_refusals`].
fn judge_agent_push(
    invocation: &GitInvocation<'_, '_>,
    cases: &[Case<'_>],
    cwd: &Path,
    config_changed: bool,
) -> Vec<Violation> {
    let (args, sub, rest) = (invocation.args, invocation.sub, invocation.rest);
    let mut found = Vec::new();
    match sub {
        "push" => {
            found.extend(agent_push_destination(
                args,
                rest,
                invocation.moved,
                cwd,
                config_changed,
            ));
            for (branch, rules, _, folds) in cases {
                with_folds(*folds, || {
                    check_agent_push(&parse_push(rest, branch), rules, &mut found);
                });
            }
        }
        // Push forms whose destinations the guard does not read: plumbing,
        // the WebDAV push, a remote helper run by hand, and `git subtree
        // push`, which runs its own `git push`.
        "send-pack" | "http-push" => found.push(agent_push_unread(&format!("`git {sub}`"))),
        "subtree" if rest.iter().any(|word| word == "push") => {
            found.push(agent_push_unread("`git subtree push`"));
        }
        _ if sub.starts_with("remote-") => {
            found.push(agent_push_unread(&format!("`git {sub}`")));
        }
        _ => {}
    }
    let mut unique: Vec<Violation> = Vec::new();
    for v in found {
        if !unique
            .iter()
            .any(|f| f.rule == v.rule && f.message == v.message)
        {
            unique.push(v);
        }
    }
    unique
}

/// Whether a segment runs git, so exec-guard's AC-15 pass must read the
/// line, as git-guard's walker dispatches it.
fn agent_push_segment(segment: &str) -> bool {
    let (mut words, mut marks) = command_argv_marked(segment);
    let written = words.len();
    strip_reserved_words(&mut words);
    marks.drain(..written - words.len());
    configuration_launch(&words, Some(&marks))
        .is_some_and(|(program, _)| matches!(program_kind(program), ProgramKind::Git))
}

/// [`check_git`] limited to what [`judge_agent_push`] needs: aliases
/// expanded, the target repositories and their cases read, and the branch
/// and configuration changes that later git calls on the line see. None of
/// git-guard's other rules run.
fn agent_push_git(
    args: &[String],
    branches: &mut BranchTracker,
    moved: &Moves<'_>,
    ctx: &GuardContext<'_>,
    out: &mut Vec<Violation>,
    depth: usize,
    cwd: &Path,
) {
    add_unique(&mut branches.planned, planned_worktrees(moved.tokens, cwd));
    let unclassified = unclassifiable_git(args).is_some();
    let Some((sub, rest)) = git_subcommand(args) else {
        branches.head_may_move = true;
        return;
    };
    branches.head_may_move |= !discard_readonly_git(sub, rest);
    if !unclassified && !GIT_BUILTINS.contains(&sub) {
        if let Ok(expansions) = expand_alias(args, sub, moved, ctx, depth, branches.config_changed)
        {
            for expanded in expansions {
                agent_push_git(&expanded, branches, moved, ctx, out, depth + 1, cwd);
            }
        }
    }
    let judged = judge_target(args, branches, moved, ctx);
    track_branch_move(
        sub,
        rest,
        &judged.track,
        branches,
        ctx.policy,
        moved.narrows,
    );
    if sub == "config" && !config_only_reads(rest) {
        branches.config_changed = true;
    }
    let invocation = GitInvocation {
        args,
        sub,
        rest,
        moved,
    };
    let mut found = judge_agent_push(&invocation, &judged.cases, cwd, branches.config_changed);
    // An unresolved target is judged above by the session's policy, which
    // does not hold that repository's default branch or list. Fail closed:
    // a push there is refused, whatever its refspecs name.
    if let (Some(why), "push") = (&judged.unresolved, sub) {
        found.push(Violation::always_blocking(
            AGENT_PUSH_RULE,
            format!(
                "`git push` runs in a repository whose policy the guard cannot read ({why}), so it may reach branches agents never push"
            ),
            "push from a readable repository whose landed policy the guard reads",
        ));
    }
    for v in found {
        if !out
            .iter()
            .any(|f| f.rule == v.rule && f.message == v.message)
        {
            out.push(v);
        }
    }
}

/// Walk the line's segments as git-guard's walker does, keeping the shell,
/// directory, branch and configuration state later git calls see, and
/// apply [`judge_agent_push`] to each git invocation.
fn agent_push_walk(
    command: &str,
    expanded: &Expanded,
    ctx: &GuardContext<'_>,
    cwd: &Path,
    out: &mut Vec<Violation>,
) {
    let mut branches = BranchTracker::new(ctx.current_branch);
    branches.line = command.to_string();
    let segments = &expanded.segments;
    let roles = flat_top_level(command).and_then(|top| map_top_level(segments, &top));
    let mut shell = ShellState::new(roles.is_some());
    let line = LineFacts::read(segments, roles.as_deref(), command);
    for (idx, segment) in segments.iter().enumerate() {
        let top_level = match roles.as_ref().map(|r| r[idx]) {
            Some(Some(join)) => {
                shell.begin(join);
                branches.begin(join);
                true
            }
            _ => false,
        };
        let mut tokens = shell_tokens(segment);
        strip_reserved_words(&mut tokens);
        if tokens.is_empty() || segment == NESTING_UNREAD || segment == "__unresolved_shell_code" {
            continue;
        }
        if let Some(dir) = cd_target(&tokens) {
            if top_level {
                if tokens[0] == "cd" || plain_pushd(segment) {
                    shell.cd(&dir);
                } else {
                    shell.observe(&tokens[0], &tokens[1..]);
                }
            }
            continue;
        }
        let (mut words, mut marks) = command_argv_marked(segment);
        let written = words.len();
        strip_reserved_words(&mut words);
        marks.drain(..written - words.len());
        let launched = configuration_launch(&words, Some(&marks));
        if top_level {
            let redirected = words.len() != tokens.len();
            shell.assign(&tokens, launched.map(|(program, _)| program), redirected);
        }
        let Some((program, args)) = launched else {
            continue;
        };
        if top_level {
            shell.observe(program, args);
        }
        if matches!(program_kind(program), ProgramKind::Git) {
            let moved = line.moves_for(&shell, top_level, &tokens);
            agent_push_git(args, &mut branches, &moved, ctx, out, 0, cwd);
        }
    }
}

/// The [`AGENT_PUSH_RULE`] refusals on `command` run in `cwd`, for
/// exec-guard (TSK-1479 AC-15). The line is parsed by git-guard's walker
/// and each git invocation judged by [`judge_agent_push`], the judgement
/// git-guard applies, without git-guard's other rules, so it reads the
/// same git calls git-guard's AC-15 findings come from. The policy is the
/// landed policy of the repository at `cwd`, read without asking the
/// remote, and only for a line that runs git; one that cannot be read is
/// the built-in policy, whose list is the default. A push into another
/// repository whose branch or landed policy cannot be read is refused,
/// since the session's policy does not hold its default branch or list.
/// Programs Git runs and
/// the line's runners reach this pass through exec-guard's own judgement
/// of them as commands.
pub(crate) fn agent_push_refusals(command: &str, cwd: &Path) -> Vec<Violation> {
    let expanded = expand_shell_commands(command);
    if !expanded.segments.iter().any(|s| agent_push_segment(s)) {
        return Vec::new();
    }
    let _facts = super::edit_guard::RepoFactsScope::enter();
    let policy = super::landed_policy::load_local(cwd)
        .map(|landed| landed.policy.git)
        .unwrap_or_default();
    let repo = super::repo::open(cwd);
    let branch = match &repo {
        Ok(Some(repo)) => super::repo::current_branch(repo)
            .unwrap_or_else(|_| super::policy::NON_UTF8_BRANCH.to_string()),
        Ok(None) => String::new(),
        Err(_) => super::policy::NON_UTF8_BRANCH.to_string(),
    };
    let common = match &repo {
        Ok(Some(repo)) => Some(repo.commondir().to_path_buf()),
        _ => None,
    };
    let _folds = super::policy::NonAsciiAliasingScope::decide(|| {
        common
            .as_deref()
            .is_none_or(super::repo::case_insensitive_git_dir)
    });
    let target = |spec: &Retarget<'_>| read_target(cwd, common.as_deref(), spec);
    let alias = |query: &AliasQuery<'_>| read_alias(cwd, query);
    let branch_name =
        |target: Option<&Retarget<'_>>, name: &str| read_branch_name(cwd, target, name);
    let ctx = GuardContext {
        policy: &policy,
        current_branch: &branch,
        integrate_token: false,
        pr_base_lookup: None,
        dir_target_lookup: Some(&target),
        alias_lookup: Some(&alias),
        branch_lookup: Some(&branch_name),
        discard_lookup: None,
        root_checkout: None,
    };
    let mut out = Vec::new();
    agent_push_walk(command, &expanded, &ctx, cwd, &mut out);
    out
}

/// The refusal for a push whose destination the guard does not read.
fn agent_push_unread(what: &str) -> Violation {
    Violation::always_blocking(
        AGENT_PUSH_RULE,
        format!("{what} can reach branches agents never push, and the guard does not read where it pushes"),
        "push with `git push <remote> <source>:refs/heads/<work branch>`, which names its destination",
    )
}

/// Whether a `git push` leaves a destination to configuration: no refspec,
/// or a refspec without `:`. A delete names its destinations, and a push of
/// every branch is judged as one.
fn push_destination_implicit(rest: &[String]) -> bool {
    let parsed = parse_options(rest, &GIT_PUSH_OPTIONS);
    let bulk_or_delete = parsed
        .long
        .iter()
        .any(|(name, _)| matches!(*name, "--delete" | "--all" | "--branches" | "--mirror"))
        || parsed.has_short(&['d']);
    if bulk_or_delete {
        return false;
    }
    let refspecs = parsed.operands.get(1..).unwrap_or_default();
    refspecs.is_empty()
        || refspecs
            .iter()
            .any(|spec| !spec.contains(':') && !spec.contains('*'))
}

/// TSK-1479 AC-15: a `git push` whose destination comes from configuration
/// (`push.default`, `remote.<name>.push`) is refused unless the guard reads
/// that configuration in every repository the push may run in and finds the
/// destination is the source's own name: `push.default` unset, `simple` or
/// `current`, and no `remote.<name>.push` mapping. Any doubt refuses: an
/// earlier command that changes configuration, a global option other than
/// `-C`, `--no-pager` or `-P`, a Git variable assigned on the line, a git
/// directory, or a read that fails.
fn agent_push_destination(
    args: &[String],
    rest: &[String],
    moved: &Moves<'_>,
    cwd: &Path,
    config_changed: bool,
) -> Option<Violation> {
    if !push_destination_implicit(rest) {
        return None;
    }
    let refuse = |why: &str| {
        Some(agent_push_unread(&format!(
            "a `git push` whose destination comes from configuration ({why})"
        )))
    };
    if config_changed {
        return refuse("an earlier command changes Git configuration");
    }
    let globals = &args[..args.len().saturating_sub(rest.len() + 1)];
    let mut index = 0;
    while let Some(word) = globals.get(index) {
        match word.as_str() {
            "-C" => index += 2,
            "--no-pager" | "-P" => index += 1,
            _ => return refuse(&format!("the global option `{word}`")),
        }
    }
    if moved.tokens.iter().any(|token| {
        token
            .split_once('=')
            .is_some_and(|(name, _)| git_variable(name))
    }) {
        return refuse("a Git variable assigned on the line");
    }
    let Ok(specs) = compose_targets(args, moved) else {
        return refuse("the repository it runs in is not resolved");
    };
    for spec in specs {
        let directory = match spec {
            None => cwd.to_path_buf(),
            Some(spec) if !spec.git_dir => cwd.join(&spec.path),
            Some(_) => return refuse("a git directory named on the line"),
        };
        let Ok(config) = crate::security::git_config::read(
            &directory,
            &[],
            &crate::security::git_config::Environment::new(),
        ) else {
            return refuse("its configuration cannot be read");
        };
        let Ok(keys) = config.keys() else {
            return refuse("its configuration cannot be read");
        };
        if keys.iter().any(|key| {
            key.starts_with("remote.")
                && key.rsplit_once('.').is_some_and(|(_, name)| name == "push")
        }) {
            return refuse("a `remote.<name>.push` mapping");
        }
        match config.get("push.default") {
            Ok(None) => {}
            Ok(Some(mode))
                if mode.eq_ignore_ascii_case("simple") || mode.eq_ignore_ascii_case("current") => {}
            Ok(Some(mode)) => return refuse(&format!("`push.default` is `{mode}`")),
            Err(_) => return refuse("`push.default` cannot be read"),
        }
    }
    None
}

fn check_push(rest: &[String], branch: &str, ctx: &GuardContext<'_>, out: &mut Vec<Violation>) {
    let push = parse_push(rest, branch);
    check_registry_push(&push, rest, out);
    check_protected_push(&push, rest, ctx, out);
}

/// The protected-branch rules on a push: `--no-verify`, force, delete and
/// direct pushes to a protected branch, bulk pushes included.
fn check_protected_push(
    push: &PushIntent,
    rest: &[String],
    ctx: &GuardContext<'_>,
    out: &mut Vec<Violation>,
) {
    let policy = ctx.policy;

    // `--no-verify` skips the pre-push hook; on a protected target that is a
    // gate bypass (an anti-bypass structural block, ADR-0007).
    if has_no_verify("push", rest) {
        let bulk_touches_protected =
            push.touches_all_branches && !policy.protected_branch_names().is_empty();
        if bulk_touches_protected {
            out.push(no_verify_violation("push", "all branches"));
        } else {
            for target in push.updates.iter().chain(push.deletions.iter()) {
                if policy.branch_is_protected_any_case(target) {
                    out.push(no_verify_violation("push", target));
                    break;
                }
            }
        }
    }

    // `--all` / `--mirror` / a wildcard refspec (`refs/heads/*`, `*:*`) update
    // — and `--mirror` also deletes — *every* branch on the remote, protected
    // ones included; an explicit target list can never be trusted to exclude
    // them (the review's bulk-push evasion). Treat it as touching all protected
    // branches (charter §6.1).
    if push.touches_all_branches {
        let protected = policy.protected_branch_names();
        if !protected.is_empty() {
            let names = protected.join(", ");
            if push.force && policy.force_push_protected.is_active() {
                out.push(Violation::new(
                    "git.force_push_protected",
                    policy.force_push_protected,
                    format!("bulk force-push (--all/--mirror/wildcard) reaches protected branches: {names}"),
                    crate::remedy::PROTECTED_BRANCH.remedy(),
                ));
            } else if policy.push_to_protected.is_active() && !ctx.integrate_token {
                out.push(Violation::new(
                    "git.push_to_protected",
                    policy.push_to_protected,
                    format!(
                        "bulk push (--all/--mirror/wildcard) reaches protected branches: {names}"
                    ),
                    crate::remedy::PROTECTED_BRANCH.remedy(),
                ));
            }
            if push.mirror && policy.delete_protected.is_active() {
                out.push(Violation::new(
                    "git.delete_protected",
                    policy.delete_protected,
                    format!("`git push --mirror` can delete protected branches to mirror local: {names}"),
                    crate::remedy::PROTECTED_DELETE.remedy(),
                ));
            }
        }
        return;
    }

    for target in &push.deletions {
        if policy.delete_protected.is_active() && policy.branch_is_protected_any_case(target) {
            out.push(Violation::new(
                "git.delete_protected",
                policy.delete_protected,
                format!("`git push` would delete protected branch '{target}' on the remote"),
                crate::remedy::PROTECTED_DELETE.remedy(),
            ));
        }
    }

    for target in &push.updates {
        let protected = policy.branch_is_protected_any_case(target);
        if push.force {
            if protected {
                if policy.force_push_protected.is_active() {
                    out.push(Violation::new(
                        "git.force_push_protected",
                        policy.force_push_protected,
                        format!("force-push to protected branch '{target}'"),
                        crate::remedy::PROTECTED_BRANCH.remedy(),
                    ));
                }
            } else if policy.force_push_unprotected.is_active() {
                // Default policy is allow (D8): rebasing feature branches is
                // normal. Only flips on if the user tightens the policy.
                out.push(Violation::new(
                    "git.force_push_unprotected",
                    policy.force_push_unprotected,
                    format!("force-push to branch '{target}'"),
                    crate::remedy::FORCE_PUSH.remedy(),
                ));
            }
        } else if protected && policy.push_to_protected.is_active() && !ctx.integrate_token {
            out.push(Violation::new(
                "git.push_to_protected",
                policy.push_to_protected,
                format!("direct push to protected branch '{target}'"),
                crate::remedy::PROTECTED_BRANCH.remedy(),
            ));
        }
    }
}

fn check_gh(args: &[String], ctx: &GuardContext<'_>, out: &mut Vec<Violation>) {
    let plain: Vec<&str> = args.iter().map(String::as_str).collect();
    if plain.first() != Some(&"pr") {
        return;
    }
    match plain.get(1) {
        // `gh pr edit` takes the same body flags, so an edited body is
        // scanned like a new one (ADR-0067).
        Some(&"create" | &"edit") => check_gh_pr_body(&plain[2..], ctx.policy, out),
        Some(&"merge") => check_gh_pr_merge(&plain[2..], ctx, out),
        _ => {}
    }
}

/// Scan a `gh pr create` or `gh pr edit` body for AI attribution / emoji
/// (charter §6.4) and policy characters (ADR-0067).
///
/// Both inline and file bodies are read before allowing publication.
fn check_gh_pr_body(rest: &[&str], policy: &GitPolicy, out: &mut Vec<Violation>) {
    if let Some(body) = flag_value(rest, &["--body", "-b"]) {
        scan_pr_body(body, policy, out);
    }
    if let Some(path) = flag_value(rest, &["--body-file", "-F"]) {
        let body = if path == "-" {
            Err("cannot read PR body from stdin".to_string())
        } else {
            std::fs::read_to_string(path)
                .map_err(|error| format!("cannot read PR body {path}: {error}"))
        };
        match body {
            Ok(body) => scan_pr_body(&body, policy, out),
            Err(error)
                if policy.ai_attribution.is_active()
                    || policy.commit_emoji.is_active()
                    || policy.policy_characters.is_active() =>
            {
                // A body that cannot be read is unscanned, whatever level
                // the scans it would have run hold: a fixed block (R-80).
                out.push(Violation::always_blocking(
                    "git.pr_body",
                    error,
                    "use a readable UTF-8 body file or an inline body",
                ));
            }
            Err(_) => {}
        }
    }
}

/// Flag AI-attribution, emoji and policy-character violations in a single
/// PR-body string.
fn scan_pr_body(body: &str, policy: &GitPolicy, out: &mut Vec<Violation>) {
    if policy.ai_attribution.is_active() {
        if let Some(which) = standards::find_attribution(body) {
            out.push(Violation::new(
                "git.ai_attribution",
                policy.ai_attribution,
                format!("PR body contains AI attribution ({which})"),
                crate::remedy::PR_AI_ATTRIBUTION.remedy(),
            ));
        }
    }
    if policy.commit_emoji.is_active() {
        if let Some(c) = standards::find_emoji(body) {
            out.push(Violation::new(
                "git.commit_emoji",
                policy.commit_emoji,
                format!("PR body contains emoji ('{c}')"),
                crate::remedy::PR_EMOJI.remedy(),
            ));
        }
    }
    if let Some(v) = standards::pr_body_policy_character(policy, body) {
        out.push(v);
    }
}

/// Guard `gh pr merge` (ADR-0007): block `--delete-branch` outright (it can
/// corrupt a worktree-checked-out root into `core.bare`), and block merges
/// into a protected base unless the base is provably unprotected.
fn check_gh_pr_merge(rest: &[&str], ctx: &GuardContext<'_>, out: &mut Vec<Violation>) {
    let policy = ctx.policy;

    // `--delete-branch` moves off the merged branch; when that branch is
    // checked out in a worktree, git has flipped the root repo to core.bare
    // (reproduced twice). Block regardless of the base branch.
    if gh_merge_deletes_branch(rest) {
        out.push(Violation::always_blocking(
            "git.pr_merge_delete_branch",
            "`gh pr merge --delete-branch` can flip the root repo to core.bare when the merged branch is checked out in a worktree".to_string(),
            "merge plain (no --delete-branch), then delete the branch from the repo root separately (`git branch -d <branch>` / `git push origin --delete <branch>`)",
        ));
        return;
    }

    if !policy.pr_merge_to_protected.is_active() {
        return;
    }

    // Cheap, bounded base introspection: allow ONLY when the base is provably
    // not protected; block on a protected base or any doubt (no lookup, an
    // unreachable API, an unrecognized target).
    let target = pr_merge_target(rest).unwrap_or_default();
    let base = ctx.pr_base_lookup.and_then(|lookup| lookup(target));
    let provably_unprotected = base
        .as_deref()
        .is_some_and(|b| !policy.branch_is_protected_any_case(b));
    if !provably_unprotected {
        out.push(Violation::new(
            "git.pr_merge_to_protected",
            policy.pr_merge_to_protected,
            "`gh pr merge` into a base that is protected or could not be confirmed unprotected"
                .to_string(),
            crate::remedy::PR_MERGE_PROTECTED.remedy(),
        ));
    }
}

/// Flags of `gh pr merge` that consume the following token.
const GH_PR_MERGE_VALUE_FLAGS: &[&str] = &[
    "--body",
    "-b",
    "--body-file",
    "-F",
    "--subject",
    "-t",
    "--match-head-commit",
    "--author-email",
];

/// The `gh pr merge [<number|url|branch>]` positional, when present. Empty /
/// absent means "the current branch's PR" — the lookup handles that.
fn pr_merge_target<'a>(rest: &[&'a str]) -> Option<&'a str> {
    let mut idx = 0;
    while idx < rest.len() {
        let t = rest[idx];
        if GH_PR_MERGE_VALUE_FLAGS.contains(&t) {
            idx += 2;
        } else if t.starts_with('-') {
            idx += 1;
        } else {
            return Some(t);
        }
    }
    None
}

/// `true` when `args` skip the client hooks with `--no-verify` (or `-n` on a
/// `git commit`, where `-n` is that flag; on push/merge `-n` means something
/// else, so only the long form counts there).
/// How an option consumes its value.
#[derive(Clone, Copy)]
enum Arity {
    /// A boolean flag, taking nothing.
    Flag,
    /// A value is required: attached (`-mmsg`, `--message=msg`) or the next
    /// token, whatever that token looks like.
    Value,
    /// A value only when attached (`-uno`, `-i.bak`, `--color=always`); a
    /// separate token is an operand, not the value.
    AttachedValue,
}

/// Git's own end-of-options terminator (parse-options, Git 2.24), accepted
/// wherever a bare `--` is and with the same effect.
const END_OF_OPTIONS: &str = "--end-of-options";

/// One command's option grammar. The long list is the single source for both
/// arity and abbreviation, so a new option is added in one place. Anything not
/// listed is a boolean flag, which is the safe default: an unlisted option
/// never swallows an operand.
struct OptionSpec {
    short: &'static [(char, Arity)],
    long: &'static [(&'static str, Arity)],
    /// The command accepts any unambiguous prefix of a long option, as Git's
    /// parse-options and GNU `getopt_long` (GNU `sed`) do, and
    /// `--end-of-options` as a terminator when it lists it. BSD `sed` and
    /// the `gh` commands (pflag) do not: for them only the written long name
    /// counts.
    git_style: bool,
}

impl OptionSpec {
    fn short_arity(&self, letter: char) -> Arity {
        self.short
            .iter()
            .find(|(candidate, _)| *candidate == letter)
            .map_or(Arity::Flag, |(_, arity)| *arity)
    }

    /// The canonical long option a written name stands for: itself when known,
    /// otherwise, for a Git command, the one known option it is an unambiguous
    /// prefix of. An ambiguous or unknown prefix resolves to nothing, which
    /// reads as a boolean flag; Git rejects an ambiguous prefix outright.
    fn resolve_long(&self, written: &str) -> Option<&'static str> {
        if let Some((exact, _)) = self.long.iter().find(|(name, _)| *name == written) {
            return Some(exact);
        }
        if !self.git_style {
            return None;
        }
        let mut candidates = self
            .long
            .iter()
            .filter(|(name, _)| name.starts_with(written));
        let (first, _) = candidates.next()?;
        candidates.next().is_none().then_some(*first)
    }

    fn long_arity(&self, name: &str) -> Arity {
        self.long
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map_or(Arity::Flag, |(_, arity)| *arity)
    }
}

/// `git branch` (git-branch(1)). `-u`/`--set-upstream-to` name an upstream and
/// the filter, sort and format options take a value; `-t`/`--track` and the
/// display options take one only when attached. `-m`, `-M`, `-c` and `-C` are
/// rename and copy actions whose branch names are operands, not values.
const GIT_BRANCH_OPTIONS: OptionSpec = OptionSpec {
    short: &[('u', Arity::Value), ('t', Arity::AttachedValue)],
    long: &[
        ("--set-upstream-to", Arity::Value),
        ("--contains", Arity::Value),
        ("--no-contains", Arity::Value),
        ("--merged", Arity::Value),
        ("--no-merged", Arity::Value),
        ("--points-at", Arity::Value),
        ("--sort", Arity::Value),
        ("--format", Arity::Value),
        ("--track", Arity::AttachedValue),
        ("--color", Arity::AttachedValue),
        ("--abbrev", Arity::AttachedValue),
        ("--column", Arity::AttachedValue),
        ("--delete", Arity::Flag),
        ("--force", Arity::Flag),
        ("--move", Arity::Flag),
        ("--copy", Arity::Flag),
        ("--list", Arity::Flag),
        ("--all", Arity::Flag),
        ("--remotes", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--verbose", Arity::Flag),
        ("--create-reflog", Arity::Flag),
        ("--unset-upstream", Arity::Flag),
        ("--edit-description", Arity::Flag),
        ("--ignore-case", Arity::Flag),
        ("--show-current", Arity::Flag),
        ("--omit-empty", Arity::Flag),
        ("--recurse-submodules", Arity::Flag),
        ("--no-color", Arity::Flag),
        ("--no-column", Arity::Flag),
        ("--no-abbrev", Arity::Flag),
        ("--no-track", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git commit` (git-commit(1)). `-m`/`--message`, `-F`, `-c`, `-C`, `-t` and
/// the metadata options take a value, so their content is never read as
/// options: `git commit --message -n` is a message, not a hook bypass.
/// `-u`/`--untracked-files` and `-S`/`--gpg-sign` take an attached mode only.
const GIT_COMMIT_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('m', Arity::Value),
        ('F', Arity::Value),
        ('c', Arity::Value),
        ('C', Arity::Value),
        ('t', Arity::Value),
        ('u', Arity::AttachedValue),
        ('S', Arity::AttachedValue),
    ],
    long: &[
        ("--message", Arity::Value),
        ("--file", Arity::Value),
        ("--reedit-message", Arity::Value),
        ("--reuse-message", Arity::Value),
        ("--template", Arity::Value),
        ("--fixup", Arity::Value),
        ("--squash", Arity::Value),
        ("--author", Arity::Value),
        ("--date", Arity::Value),
        ("--cleanup", Arity::Value),
        ("--trailer", Arity::Value),
        ("--pathspec-from-file", Arity::Value),
        ("--untracked-files", Arity::AttachedValue),
        ("--gpg-sign", Arity::AttachedValue),
        ("--no-verify", Arity::Flag),
        ("--verify", Arity::Flag),
        ("--all", Arity::Flag),
        ("--patch", Arity::Flag),
        ("--amend", Arity::Flag),
        ("--allow-empty", Arity::Flag),
        ("--allow-empty-message", Arity::Flag),
        ("--reset-author", Arity::Flag),
        ("--short", Arity::Flag),
        ("--branch", Arity::Flag),
        ("--no-branch", Arity::Flag),
        ("--porcelain", Arity::Flag),
        ("--long", Arity::Flag),
        ("--null", Arity::Flag),
        ("--signoff", Arity::Flag),
        ("--no-signoff", Arity::Flag),
        ("--edit", Arity::Flag),
        ("--no-edit", Arity::Flag),
        ("--no-post-rewrite", Arity::Flag),
        ("--include", Arity::Flag),
        ("--only", Arity::Flag),
        ("--pathspec-file-nul", Arity::Flag),
        ("--verbose", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--dry-run", Arity::Flag),
        ("--status", Arity::Flag),
        ("--no-status", Arity::Flag),
        ("--no-gpg-sign", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git config` (git-config(1)): the legacy mode options and those of the
/// `get`/`set`/`unset`/`list`/`edit` subcommands. The file, blob, type,
/// default, comment and pattern options take a value, so it is never read as
/// a key; the mode options are what [`config_writes_hooks_path`] reads.
const GIT_CONFIG_OPTIONS: OptionSpec = OptionSpec {
    short: &[('f', Arity::Value)],
    long: &[
        ("--file", Arity::Value),
        ("--blob", Arity::Value),
        ("--type", Arity::Value),
        ("--default", Arity::Value),
        ("--comment", Arity::Value),
        ("--value", Arity::Value),
        ("--url", Arity::Value),
        ("--get", Arity::Flag),
        ("--get-all", Arity::Flag),
        ("--get-regexp", Arity::Flag),
        ("--get-urlmatch", Arity::Flag),
        ("--get-color", Arity::Flag),
        ("--get-colorbool", Arity::Flag),
        ("--list", Arity::Flag),
        ("--add", Arity::Flag),
        ("--append", Arity::Flag),
        ("--replace-all", Arity::Flag),
        ("--unset", Arity::Flag),
        ("--unset-all", Arity::Flag),
        ("--rename-section", Arity::Flag),
        ("--remove-section", Arity::Flag),
        ("--edit", Arity::Flag),
        ("--global", Arity::Flag),
        ("--system", Arity::Flag),
        ("--local", Arity::Flag),
        ("--worktree", Arity::Flag),
        ("--all", Arity::Flag),
        ("--regexp", Arity::Flag),
        ("--fixed-value", Arity::Flag),
        ("--bool", Arity::Flag),
        ("--int", Arity::Flag),
        ("--bool-or-int", Arity::Flag),
        ("--path", Arity::Flag),
        ("--expiry-date", Arity::Flag),
        ("--no-type", Arity::Flag),
        ("--null", Arity::Flag),
        ("--name-only", Arity::Flag),
        ("--show-origin", Arity::Flag),
        ("--show-scope", Arity::Flag),
        ("--includes", Arity::Flag),
        ("--no-includes", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git update-ref` (git-update-ref(1)): only `-m <reason>` takes a value.
const GIT_UPDATE_REF_OPTIONS: OptionSpec = OptionSpec {
    short: &[('m', Arity::Value)],
    long: &[
        ("--stdin", Arity::Flag),
        ("--no-deref", Arity::Flag),
        ("--create-reflog", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `name` after `prefix`, the prefix compared without regard to ASCII case.
/// Git accepts a ref name such as `REFS/REMOTES/origin/main` or
/// `Refs/Heads/main`, and on a case-insensitive filesystem stores it as the
/// loose ref `refs/remotes/origin/main` or `refs/heads/main`, so a guard
/// that matched only the exact bytes would let the write through.
pub(crate) fn strip_ref_prefix<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let head = name.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &name[prefix.len()..])
}

/// `true` when `name` may be stored as another, guarded ref, so it is
/// refused, failing closed (TSK-381 SF-3): its `refs/` prefix matches only
/// without regard to case, or, where the git directory is on a
/// case-insensitive filesystem ([`super::policy::non_ascii_aliasing`]), it
/// holds a non-ASCII byte, which such a filesystem may fold to an ASCII
/// letter (`ſ` names the same file as `s`). A name the agent types is judged
/// this way in git-guard.
pub(crate) fn ref_name_aliases(name: &str) -> bool {
    (!name.is_ascii() && super::policy::non_ascii_aliasing())
        || (!name.starts_with("refs/") && strip_ref_prefix(name, "refs/").is_some())
}

/// [`ref_name_aliases`] for a reference-transaction line: a non-ASCII name
/// under exactly `refs/remotes/` or `refs/tags/` is what `git fetch` writes
/// for such a remote branch or tag. A remote-tracking name is guarded instead
/// by the hook's folded-collision check and its protected-name check, which
/// refuse one that lands on another ref (TSK-381 SF-4, Codex F3).
pub(crate) fn transaction_ref_aliases(name: &str) -> bool {
    ref_name_aliases(name) && !(name.starts_with("refs/remotes/") || name.starts_with("refs/tags/"))
}

/// The `update-ref` or `symbolic-ref` write in `args` names a ref by a
/// spelling that [`ref_name_aliases`] refuses.
pub(super) fn ref_plumbing_aliases(sub: &str, args: &[String]) -> bool {
    let parsed = parse_options(args, &GIT_UPDATE_REF_OPTIONS);
    ref_plumbing_writes(sub, args, &parsed)
        && parsed.operands.iter().any(|name| ref_name_aliases(name))
}

fn ref_plumbing_writes(sub: &str, args: &[String], parsed: &ParsedOptions<'_>) -> bool {
    sub == "update-ref"
        || parsed.has_short(&['d'])
        || args.iter().any(|arg| arg == "--delete")
        || parsed.operands.len() >= 2
}

pub(super) fn ref_plumbing_tampers(sub: &str, args: &[String]) -> bool {
    let parsed = parse_options(args, &GIT_UPDATE_REF_OPTIONS);
    ref_plumbing_writes(sub, args, &parsed)
        && (parsed.has_long("--stdin")
            || parsed
                .operands
                .iter()
                .any(|name| strip_ref_prefix(name, "refs/remotes/").is_some()))
}

/// `git reset` (git-reset(1)): the mode options are booleans, and only the
/// pathspec sources take a value.
const GIT_RESET_OPTIONS: OptionSpec = OptionSpec {
    short: &[],
    long: &[
        ("--hard", Arity::Flag),
        ("--soft", Arity::Flag),
        ("--mixed", Arity::Flag),
        ("--merge", Arity::Flag),
        ("--keep", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--no-refresh", Arity::Flag),
        ("--recurse-submodules", Arity::AttachedValue),
        ("--pathspec-from-file", Arity::Value),
        ("--pathspec-file-nul", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `git rebase` (git-rebase(1)). The options that take a value, so none of
/// them is read as the `<upstream>` or `<branch>` operand.
const GIT_REBASE_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('i', Arity::Flag),
        ('q', Arity::Flag),
        ('v', Arity::Flag),
        ('n', Arity::Flag),
        ('f', Arity::Flag),
        ('m', Arity::Flag),
        ('h', Arity::Flag),
        ('s', Arity::Value),
        ('X', Arity::Value),
        ('x', Arity::Value),
        ('C', Arity::Value),
        ('S', Arity::AttachedValue),
        ('r', Arity::Flag),
    ],
    long: &[
        ("--keep-base", Arity::Flag),
        ("--no-keep-base", Arity::Flag),
        ("--verify", Arity::Flag),
        ("--no-verify", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--no-quiet", Arity::Flag),
        ("--verbose", Arity::Flag),
        ("--no-verbose", Arity::Flag),
        ("--stat", Arity::Flag),
        ("--no-stat", Arity::Flag),
        ("--signoff", Arity::Flag),
        ("--no-signoff", Arity::Flag),
        ("--committer-date-is-author-date", Arity::Flag),
        ("--no-committer-date-is-author-date", Arity::Flag),
        ("--reset-author-date", Arity::Flag),
        ("--no-reset-author-date", Arity::Flag),
        ("--ignore-date", Arity::Flag),
        ("--ignore-whitespace", Arity::Flag),
        ("--no-ignore-whitespace", Arity::Flag),
        ("--force-rebase", Arity::Flag),
        ("--no-force-rebase", Arity::Flag),
        ("--ff", Arity::Flag),
        ("--no-ff", Arity::Flag),
        ("--continue", Arity::Flag),
        ("--skip", Arity::Flag),
        ("--abort", Arity::Flag),
        ("--quit", Arity::Flag),
        ("--edit-todo", Arity::Flag),
        ("--show-current-patch", Arity::Flag),
        ("--apply", Arity::Flag),
        ("--merge", Arity::Flag),
        ("--interactive", Arity::Flag),
        ("--no-interactive", Arity::Flag),
        ("--rerere-autoupdate", Arity::Flag),
        ("--no-rerere-autoupdate", Arity::Flag),
        ("--autosquash", Arity::Flag),
        ("--no-autosquash", Arity::Flag),
        ("--update-refs", Arity::Flag),
        ("--no-update-refs", Arity::Flag),
        ("--autostash", Arity::Flag),
        ("--no-autostash", Arity::Flag),
        ("--fork-point", Arity::Flag),
        ("--no-fork-point", Arity::Flag),
        ("--reschedule-failed-exec", Arity::Flag),
        ("--no-reschedule-failed-exec", Arity::Flag),
        ("--reapply-cherry-picks", Arity::Flag),
        ("--no-reapply-cherry-picks", Arity::Flag),
        ("--no-exec", Arity::Flag),
        ("--no-rebase-merges", Arity::Flag),
        ("--no-gpg-sign", Arity::Flag),
        ("--no-root", Arity::Flag),
        ("--help", Arity::Flag),
        ("--onto", Arity::Value),
        ("--strategy", Arity::Value),
        ("--strategy-option", Arity::Value),
        ("--exec", Arity::Value),
        ("--whitespace", Arity::Value),
        ("--empty", Arity::Value),
        ("--trailer", Arity::Value),
        ("--gpg-sign", Arity::AttachedValue),
        ("--rebase-merges", Arity::AttachedValue),
        ("--root", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// The `<branch>` a `git rebase` checks out and rewrites, when one is given:
/// the second operand, or the first with `--root`.
fn rebase_branch(rest: &[String]) -> Option<&str> {
    let parsed = parse_options(rest, &GIT_REBASE_OPTIONS);
    let at = usize::from(!parsed.has_long("--root"));
    parsed.operands.get(at).copied()
}

/// `git push` (git-push(1)). The destructive options are what the guard reads,
/// so they resolve through the same abbreviation rule as every other command.
const GIT_PUSH_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('o', Arity::Value),
        ('f', Arity::Flag),
        ('d', Arity::Flag),
        ('u', Arity::Flag),
        ('q', Arity::Flag),
        ('v', Arity::Flag),
        ('n', Arity::Flag),
        ('4', Arity::Flag),
        ('6', Arity::Flag),
    ],
    long: &[
        ("--force", Arity::Flag),
        ("--force-with-lease", Arity::AttachedValue),
        ("--force-if-includes", Arity::Flag),
        ("--no-force-if-includes", Arity::Flag),
        ("--delete", Arity::Flag),
        ("--mirror", Arity::Flag),
        ("--all", Arity::Flag),
        ("--branches", Arity::Flag),
        ("--tags", Arity::Flag),
        ("--follow-tags", Arity::Flag),
        ("--no-follow-tags", Arity::Flag),
        ("--prune", Arity::Flag),
        ("--atomic", Arity::Flag),
        ("--dry-run", Arity::Flag),
        ("--porcelain", Arity::Flag),
        ("--set-upstream", Arity::Flag),
        ("--no-verify", Arity::Flag),
        ("--verify", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--verbose", Arity::Flag),
        ("--progress", Arity::Flag),
        ("--no-progress", Arity::Flag),
        ("--thin", Arity::Flag),
        ("--no-thin", Arity::Flag),
        ("--ipv4", Arity::Flag),
        ("--ipv6", Arity::Flag),
        ("--signed", Arity::AttachedValue),
        ("--no-signed", Arity::Flag),
        ("--repo", Arity::Value),
        ("--receive-pack", Arity::Value),
        ("--exec", Arity::Value),
        ("--push-option", Arity::Value),
        ("--recurse-submodules", Arity::Value),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

/// `gh pr merge` (pflag). No prefix abbreviation, so `--del` is not
/// `--delete-branch`; boolean shorthands cluster (`-ds`, `-sd`), and a boolean
/// long option takes an attached `=true`/`=false` without consuming the next
/// token. Only the flags that carry a value are listed as such.
const GH_PR_MERGE_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('b', Arity::Value),
        ('F', Arity::Value),
        ('t', Arity::Value),
    ],
    long: &[
        ("--body", Arity::Value),
        ("--body-file", Arity::Value),
        ("--subject", Arity::Value),
        ("--match-head-commit", Arity::Value),
        ("--author-email", Arity::Value),
        ("--delete-branch", Arity::Flag),
        ("--admin", Arity::Flag),
        ("--auto", Arity::Flag),
        ("--disable-auto", Arity::Flag),
        ("--merge", Arity::Flag),
        ("--rebase", Arity::Flag),
        ("--squash", Arity::Flag),
    ],
    git_style: false,
};

/// GNU `sed`: `-e` a script, `-f` a script file, `-l` a line length; `-i`
/// takes the backup suffix only when attached (`-i.bak`), so a separate
/// token stays an operand. Its long options go through `getopt_long`, which
/// accepts any unambiguous prefix (`--in-pl`), so every GNU long option is
/// listed for the prefix to be judged against.
const SED_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('e', Arity::Value),
        ('f', Arity::Value),
        ('l', Arity::Value),
        ('i', Arity::AttachedValue),
    ],
    long: &[
        ("--expression", Arity::Value),
        ("--file", Arity::Value),
        ("--line-length", Arity::Value),
        ("--in-place", Arity::AttachedValue),
        ("--quiet", Arity::Flag),
        ("--silent", Arity::Flag),
        ("--debug", Arity::Flag),
        ("--follow-symlinks", Arity::Flag),
        ("--posix", Arity::Flag),
        ("--regexp-extended", Arity::Flag),
        ("--separate", Arity::Flag),
        ("--sandbox", Arity::Flag),
        ("--unbuffered", Arity::Flag),
        ("--null-data", Arity::Flag),
        ("--zero-terminated", Arity::Flag),
        ("--binary", Arity::Flag),
        ("--help", Arity::Flag),
        ("--version", Arity::Flag),
    ],
    git_style: true,
};

/// BSD `sed` (macOS): `-i` and `-I` edit in place and always take the
/// backup suffix, attached or as the next token, so `sed -i '' s/a/b/ file`
/// edits `file` with no backup. `-l` is a flag (line-buffered output), and
/// there are no long options.
const BSD_SED_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('e', Arity::Value),
        ('f', Arity::Value),
        ('i', Arity::Value),
        ('I', Arity::Value),
    ],
    long: &[],
    git_style: false,
};

/// The two `sed` grammars. The guard cannot tell which `sed` runs, so a
/// command line is read both ways and what either reading writes counts.
const SED_GRAMMARS: [&OptionSpec; 2] = [&SED_OPTIONS, &BSD_SED_OPTIONS];

/// Does this `sed` invocation edit its input in place, in either grammar?
fn requests_in_place(args: &[String]) -> bool {
    let gnu = parse_options(args, &SED_OPTIONS);
    let bsd = parse_options(args, &BSD_SED_OPTIONS);
    gnu.has_short(&['i']) || gnu.has_long("--in-place") || bsd.has_short(&['i', 'I'])
}

/// The argument indices of the files an in-place `sed` may write, in either
/// grammar. The script operand, the backup suffix and the option values are
/// never files.
fn sed_file_operand_indices(args: &[String]) -> Vec<usize> {
    let mut indices = Vec::new();
    for spec in SED_GRAMMARS {
        for at in sed_operand_indices_in(args, spec) {
            if !indices.contains(&at) {
                indices.push(at);
            }
        }
    }
    indices
}

/// The files an in-place `sed` may write, in either grammar. The script
/// operand, the backup suffix and the option values are never files.
#[cfg(test)]
fn sed_file_operands(args: &[String]) -> Vec<&str> {
    let mut files = Vec::new();
    for at in sed_file_operand_indices(args) {
        let operand = args[at].as_str();
        if !files.contains(&operand) {
            files.push(operand);
        }
    }
    files
}

/// A `sed` script file read for the guard, or why it could not be.
#[derive(Debug)]
enum SedRead<T> {
    Read(T),
    Unreadable { file: String, why: String },
}

fn read_sed_script(file: &str, cwd: &Path) -> SedRead<String> {
    use std::io::Read;
    let unreadable = |why: String| SedRead::Unreadable {
        file: file.into(),
        why,
    };
    let metadata = match std::fs::metadata(cwd.join(file)) {
        Ok(metadata) => metadata,
        Err(error) => return unreadable(error.to_string()),
    };
    if !metadata.is_file() {
        return unreadable("not a regular script file".into());
    }
    if metadata.len() > SED_SCRIPT_LIMIT {
        return unreadable(format!("exceeds {SED_SCRIPT_LIMIT} byte limit"));
    }
    let input = match std::fs::File::open(cwd.join(file)) {
        Ok(input) => input,
        Err(error) => return unreadable(error.to_string()),
    };
    match input.metadata() {
        Ok(metadata) if !metadata.is_file() => {
            return unreadable("script is no longer a regular file".into())
        }
        Ok(metadata) if metadata.len() > SED_SCRIPT_LIMIT => {
            return unreadable(format!("exceeds {SED_SCRIPT_LIMIT} byte limit"))
        }
        Ok(_) => {}
        Err(error) => return unreadable(error.to_string()),
    }
    let mut bytes = Vec::new();
    if let Err(error) = input.take(SED_SCRIPT_LIMIT + 1).read_to_end(&mut bytes) {
        return unreadable(error.to_string());
    }
    if bytes.len() as u64 > SED_SCRIPT_LIMIT {
        return unreadable(format!("exceeds {SED_SCRIPT_LIMIT} byte limit"));
    }
    match String::from_utf8(bytes) {
        Ok(text) => SedRead::Read(text),
        Err(error) => unreadable(format!("not valid UTF-8: {error}")),
    }
}

/// The names, command words and commands of a `sed` script ([`sed_script_split`]).
type SedSplit = (Vec<String>, Vec<String>, Vec<String>);

/// One piece of a `sed` script as a grammar reads the command line.
enum SedPiece<'a> {
    /// The text of `-e`, `--expression`, or the script operand.
    Text(&'a str),
    /// A `-f` or `--file` script file.
    File(&'a str),
}

/// The script pieces of a `sed` command line in the order `sed` joins them,
/// as one grammar reads it: every `-e` and `-f` value, else the first
/// operand.
fn sed_script_pieces<'a>(args: &'a [String], spec: &OptionSpec) -> Vec<SedPiece<'a>> {
    let parsed = parse_options(args, spec);
    let mut pieces: Vec<SedPiece<'a>> = parsed
        .values
        .iter()
        .filter_map(|(seen, value)| match seen {
            Seen::Short('e') | Seen::Long("--expression", _) => Some(SedPiece::Text(value)),
            Seen::Short('f') | Seen::Long("--file", _) => Some(SedPiece::File(value)),
            _ => None,
        })
        .collect();
    if pieces.is_empty() {
        pieces.extend(parsed.operands.first().copied().map(SedPiece::Text));
    }
    pieces
}

/// The arguments that are script text in both grammars: a script is data,
/// never a path, wherever the two readings agree on it. A script one
/// grammar reads as a file or a backup suffix stays a word to judge.
fn sed_script_flags(args: &[String]) -> Vec<bool> {
    sed_script_flags_mode(args, true)
}

/// The arguments that are script text in either `sed` grammar (GNU or BSD).
/// Used only to omit quoted, non-expanding script text from `line_names` after
/// `enforcement_text` and `sed_integrity_violation` have judged every argument.
fn sed_any_script_flags(args: &[String]) -> Vec<bool> {
    sed_script_flags_mode(args, false)
}

fn sed_script_flags_mode(args: &[String], require_both: bool) -> Vec<bool> {
    let texts = |spec: &OptionSpec| -> Vec<&str> {
        sed_script_pieces(args, spec)
            .into_iter()
            .filter_map(|piece| match piece {
                SedPiece::Text(text) => Some(text),
                SedPiece::File(_) => None,
            })
            .collect()
    };
    let gnu = texts(&SED_OPTIONS);
    let bsd = texts(&BSD_SED_OPTIONS);
    let is_arg = |texts: &[&str], arg: &String| {
        texts
            .iter()
            .any(|text| std::ptr::eq(text.as_ptr(), arg.as_ptr()) && text.len() == arg.len())
    };
    args.iter()
        .map(|arg| {
            if require_both {
                is_arg(&gnu, arg) && is_arg(&bsd, arg)
            } else {
                is_arg(&gnu, arg) || is_arg(&bsd, arg)
            }
        })
        .collect()
}

/// The file names the scripts of a `sed` command line may write: the names
/// the script reader finds in the script each grammar reads (the exact name
/// of each `w`, `W` and `s///w`, the names a shorter reading gives, and for
/// a script the reader does not model, the text reading), and the words of
/// each shell command the script runs (GNU `e`, the `e` flag of `s`). `cwd` is where a
/// `-f` script file is read; without it the files are skipped.
fn sed_script_names(args: &[String], cwd: Option<&Path>) -> SedRead<Vec<String>> {
    match sed_script_split(args, cwd) {
        SedRead::Read((mut names, run, _)) => {
            for word in run {
                if !names.contains(&word) {
                    names.push(word);
                }
            }
            SedRead::Read(names)
        }
        SedRead::Unreadable { file, why } => SedRead::Unreadable { file, why },
    }
}

/// [`sed_script_names`] in three lists: the names the script writes, the
/// words of the shell commands it runs, and those commands as decoded. An
/// absolute `-f` script file is read without `cwd`; a relative one needs it.
fn sed_script_split(args: &[String], cwd: Option<&Path>) -> SedRead<SedSplit> {
    let mut scripts: Vec<String> = Vec::new();
    for spec in SED_GRAMMARS {
        let mut joined: Vec<String> = Vec::new();
        for piece in sed_script_pieces(args, spec) {
            match piece {
                SedPiece::Text(text) => joined.push(text.to_string()),
                SedPiece::File(file) => {
                    let cwd = match cwd {
                        Some(cwd) => cwd,
                        None if Path::new(file).is_absolute() => Path::new("/"),
                        None => continue,
                    };
                    match read_sed_script(file, cwd) {
                        SedRead::Read(text) => joined.push(text),
                        SedRead::Unreadable { file, why } => {
                            return SedRead::Unreadable { file, why }
                        }
                    }
                }
            }
        }
        let script = joined.join("\n");
        if !scripts.contains(&script) {
            scripts.push(script);
        }
    }
    let mut names: Vec<String> = Vec::new();
    let mut run: Vec<String> = Vec::new();
    let mut commands: Vec<String> = Vec::new();
    for script in &scripts {
        let reading = crate::security::sed_script::read_script(script);
        if reading.unmodelled.is_none() {
            for command in &reading.commands {
                if !commands.contains(command) {
                    commands.push(command.clone());
                }
            }
        }
        for name in reading.candidates() {
            if !names.iter().any(|seen| seen == name) {
                names.push(name.to_string());
            }
        }
        // GNU `e` and the `e` flag of `s` run a shell command, which can
        // write a file by a short name: its words are names too. They are
        // read as the shell reads them: split at blanks and operators, and
        // again with quotes and escapes removed.
        // A command that is not plain words may write any file below its
        // directory: the any-depth pattern stands for it.
        if reading.complex && !run.iter().any(|word| word == "**") {
            run.push("**".to_string());
        }
        for command in &reading.commands {
            let split = words_of(std::iter::once(command));
            let unquoted = expand_commands(command)
                .iter()
                .flat_map(|segment| shell_tokens(segment))
                .collect::<Vec<_>>();
            for word in split.iter().chain(&unquoted) {
                if !run.contains(word) {
                    run.push(word.clone());
                }
            }
        }
    }
    SedRead::Read((names, run, commands))
}

thread_local! {
    /// How many `sed` script files the commands being judged are nested in.
    static SED_FILE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The commands GNU `e` and the `e` flag of `s` run from a `-f` or `--file`
/// script, judged as the inline ones are: each is a nested shell body
/// (`sh -c '...'`), judged in the directory `sed` runs in, so every writer
/// check applies (TSK-290 review round 5). A script that runs `sed` on
/// another script file nests; past [`NESTING_LIMIT`] it is refused.
fn sed_file_command_violation(
    args: &[String],
    level: PolicyLevel,
    cwd: &Path,
    payload_cwd: &Path,
) -> Option<Violation> {
    let has_file = SED_GRAMMARS.iter().any(|spec| {
        sed_script_pieces(args, spec)
            .iter()
            .any(|piece| matches!(piece, SedPiece::File(_)))
    });
    if !has_file {
        return None;
    }
    let SedRead::Read((_, _, commands)) = sed_script_split(args, Some(cwd)) else {
        return None;
    };
    let depth = SED_FILE_DEPTH.with(std::cell::Cell::get);
    if depth >= NESTING_LIMIT {
        return Some(hook_integrity_violation(
            level,
            format!(
                "`sed` script files run `sed` script files more than {NESTING_LIMIT} levels deep, past what the guard reads"
            ),
        ));
    }
    SED_FILE_DEPTH.with(|d| d.set(depth + 1));
    let found = commands.iter().find_map(|command| {
        let segments = expand_commands(command);
        let run = run_dirs(&segments, cwd);
        segments.iter().find_map(|segment| {
            integrity_write_in_run(
                &shell_tokens(segment),
                &redirect_writes(segment),
                level,
                &run,
                payload_cwd,
                command,
            )
        })
    });
    SED_FILE_DEPTH.with(|d| d.set(depth));
    found
}

/// The paths a `sed` command may write, whether or not it edits in place:
/// the files its script writes ([`sed_script_names`]), read from the script
/// by sed's grammar, so a letter `w` in a pattern, replacement or text is
/// not a command (issue 147). Every `-e`, `--expression`, script operand and
/// readable `-f` script is read. A name that is not an enforcement path is
/// harmless, so over-reading never refuses a legitimate script. The backup
/// an in-place edit writes is a candidate too: the file name plus its
/// suffix, or a GNU suffix with `*` replaced by the file name
/// (`-i'dir/*'`).
fn sed_script_writes(args: &[String], cwd: &Path) -> SedRead<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |candidate: &str| {
        let candidate = candidate.trim_start_matches([' ', '\t']);
        if !candidate.is_empty() && !out.iter().any(|c| c == candidate) {
            out.push(candidate.to_string());
        }
    };
    match sed_script_names(args, Some(cwd)) {
        SedRead::Read(names) => names.iter().for_each(|name| add(name)),
        SedRead::Unreadable { file, why } => return SedRead::Unreadable { file, why },
    }
    let gnu = parse_options(args, &SED_OPTIONS);
    let bsd = parse_options(args, &BSD_SED_OPTIONS);
    let gnu_suffixes = gnu.values_of('i', "--in-place");
    let mut bsd_suffixes = bsd.values_of('i', "");
    bsd_suffixes.extend(bsd.values_of('I', ""));
    for (spec, suffixes) in [
        (&SED_OPTIONS, gnu_suffixes),
        (&BSD_SED_OPTIONS, bsd_suffixes),
    ] {
        for suffix in suffixes.iter().filter(|s| !s.is_empty()) {
            for file in sed_operands_in(args, spec) {
                if suffix.contains('*') {
                    let name = Path::new(file)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(file);
                    let backup = suffix.replace('*', name);
                    add(&backup);
                    if let Some(dir) = Path::new(file)
                        .parent()
                        .filter(|d| !d.as_os_str().is_empty())
                    {
                        add(&crate::portable_path::slashed(&dir.join(&backup)));
                    }
                } else {
                    add(&format!("{file}{suffix}"));
                }
            }
        }
    }
    SedRead::Read(out)
}

/// For commands where only the presence of a long flag matters and no option
/// arity is modelled.
const PLAIN_OPTIONS: OptionSpec = OptionSpec {
    short: &[],
    long: &[],
    git_style: false,
};

/// One option as it was met on the command line, in encounter order.
#[derive(Clone, Copy)]
enum Seen<'a> {
    Short(char),
    Long(&'a str, Option<&'a str>),
}

/// The options and operands of one command line. A long option keeps the
/// value written onto it, so `--delete-branch=false` is distinguishable from
/// `--delete-branch`; `sequence` keeps every option in the order it was
/// written, for flags whose last assignment wins.
struct ParsedOptions<'a> {
    /// Unclassified options and missing required values, for strict readers.
    unread: Vec<&'a str>,
    /// Known options whose required value is absent.
    missing: Vec<&'a str>,
    ended: bool,
    /// How many operands came before the `--` that ended the options, when
    /// one did. `--end-of-options` ends them too but leaves a later `--` as
    /// an operand, which Git commands such as `checkout` still read as the
    /// pathspec separator.
    separated: Option<usize>,
    short: Vec<char>,
    long: Vec<(&'a str, Option<&'a str>)>,
    sequence: Vec<Seen<'a>>,
    operands: Vec<&'a str>,
    operand_indices: Vec<usize>,
    /// The value each value-taking option was given, attached or from the
    /// next token, in encounter order.
    values: Vec<(Seen<'a>, &'a str)>,
}

impl<'a> ParsedOptions<'a> {
    fn has_short(&self, letters: &[char]) -> bool {
        self.short.iter().any(|letter| letters.contains(letter))
    }

    /// The values given to the short option `letter` or the long option
    /// `name` (canonical), in encounter order.
    fn values_of(&self, letter: char, name: &str) -> Vec<&'a str> {
        self.values
            .iter()
            .filter(|(seen, _)| match seen {
                Seen::Short(l) => *l == letter,
                Seen::Long(n, _) => *n == name,
            })
            .map(|(_, value)| *value)
            .collect()
    }

    fn has_long(&self, name: &str) -> bool {
        self.long.iter().any(|(written, _)| *written == name)
    }

    fn extend_operands<S: AsRef<str>>(&mut self, args: &'a [S], from: usize) {
        self.operands.extend(args[from..].iter().map(AsRef::as_ref));
        self.operand_indices.extend(from..args.len());
    }
}

/// Walk the arguments once, in order, the way the command's own parser does.
/// An option that requires a value takes it first, attached or from the next
/// token, before anything later is interpreted, so a value that happens to
/// read as `--` or `--no-verify` is the value it is. Only a `--` reached as an
/// option ends the options; every token after it is an operand, including one
/// that begins with `-`.
fn parse_options<'a, S: AsRef<str>>(args: &'a [S], spec: &OptionSpec) -> ParsedOptions<'a> {
    parse_options_mode(args, spec, false)
}

fn parse_options_mode<'a, S: AsRef<str>>(
    args: &'a [S],
    spec: &OptionSpec,
    stop_at_operand: bool,
) -> ParsedOptions<'a> {
    let mut parsed = ParsedOptions {
        unread: Vec::new(),
        missing: Vec::new(),
        ended: false,
        separated: None,
        short: Vec::new(),
        long: Vec::new(),
        sequence: Vec::new(),
        operands: Vec::new(),
        operand_indices: Vec::new(),
        values: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let token = args[index].as_ref();
        index += 1;
        if let Some(body) = token.strip_prefix("--") {
            if body.is_empty() {
                parsed.ended = true;
                parsed.separated = Some(parsed.operands.len());
                parsed.extend_operands(args, index);
                return parsed;
            }
            let (name, attached) = match body.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (body, None),
            };
            let written = &token[..name.len() + 2];
            let canonical = spec.resolve_long(written);
            if canonical == Some(END_OF_OPTIONS) {
                parsed.ended = true;
                parsed.extend_operands(args, index);
                return parsed;
            }
            if canonical.is_none() {
                parsed.unread.push(token);
            }
            let name = canonical.unwrap_or(written);
            parsed.long.push((name, attached));
            parsed.sequence.push(Seen::Long(name, attached));
            if let Some(value) = attached {
                parsed.values.push((Seen::Long(name, attached), value));
            } else if canonical.is_some_and(|n| matches!(spec.long_arity(n), Arity::Value)) {
                if let Some(value) = args.get(index) {
                    parsed.values.push((Seen::Long(name, None), value.as_ref()));
                } else {
                    parsed.unread.push(token);
                    parsed.missing.push(token);
                }
                index += 1;
            }
            continue;
        }
        let Some(cluster) = token.strip_prefix('-').filter(|rest| !rest.is_empty()) else {
            parsed.operands.push(token);
            parsed.operand_indices.push(index - 1);
            if stop_at_operand {
                parsed.extend_operands(args, index);
                return parsed;
            }
            continue;
        };
        for (offset, letter) in cluster.char_indices() {
            if !spec.short.iter().any(|(known, _)| *known == letter) {
                parsed.unread.push(token);
            }
            parsed.short.push(letter);
            parsed.sequence.push(Seen::Short(letter));
            let rest = &cluster[offset + letter.len_utf8()..];
            match spec.short_arity(letter) {
                Arity::Flag => {}
                Arity::AttachedValue => {
                    if !rest.is_empty() {
                        parsed.values.push((Seen::Short(letter), rest));
                    }
                    break;
                }
                Arity::Value => {
                    if rest.is_empty() {
                        if let Some(value) = args.get(index) {
                            parsed.values.push((Seen::Short(letter), value.as_ref()));
                        } else {
                            parsed.unread.push(token);
                            parsed.missing.push(token);
                        }
                        index += 1;
                    } else {
                        parsed.values.push((Seen::Short(letter), rest));
                    }
                    break;
                }
            }
        }
    }
    parsed
}

/// Does this `git branch` invocation ask to delete a branch? The delete flag
/// is recognized standalone, inside a cluster, and as the long form.
fn requests_branch_delete(args: &[String]) -> bool {
    let parsed = parse_options(args, &GIT_BRANCH_OPTIONS);
    parsed.has_short(&['d', 'D']) || parsed.has_long("--delete")
}

/// The branch names a `git branch` invocation operates on: the operands, with
/// option values consumed and everything after `--` kept, however it is
/// spelled.
fn branch_operands(args: &[String]) -> Vec<&str> {
    parse_options(args, &GIT_BRANCH_OPTIONS).operands
}

/// Does this `gh pr merge` invocation ask to delete the merged branch? The
/// flag is read as `-d` anywhere, including inside a cluster of boolean
/// shorthands (`-ds`, `-sd`), as the written long name, and with an attached
/// `=<bool>`. pflag assigns the flag each time it is written, so the last
/// assignment in argument order wins: `--delete-branch=false -sd` deletes and
/// `-sd --delete-branch=false` does not. A value that is neither true nor
/// false reads as a request, which fails toward the block.
fn gh_merge_deletes_branch(args: &[&str]) -> bool {
    parse_options(args, &GH_PR_MERGE_OPTIONS)
        .sequence
        .iter()
        .fold(false, |current, seen| match seen {
            Seen::Short('d') | Seen::Long("--delete-branch", None) => true,
            Seen::Long("--delete-branch", Some(value)) => {
                !matches!(value.to_ascii_lowercase().as_str(), "0" | "f" | "false")
            }
            _ => current,
        })
}

fn has_no_verify(sub: &str, args: &[String]) -> bool {
    let commit = sub == "commit";
    let parsed = parse_options(
        args,
        if commit {
            &GIT_COMMIT_OPTIONS
        } else {
            &PLAIN_OPTIONS
        },
    );
    parsed.has_long("--no-verify") || (commit && parsed.has_short(&['n']))
}

fn maybe_no_verify(
    sub: &str,
    args: &[String],
    branch: &str,
    policy: &GitPolicy,
    out: &mut Vec<Violation>,
) {
    if has_no_verify(sub, args) && policy.branch_is_protected_any_case(branch) {
        out.push(no_verify_violation(sub, branch));
    }
}

fn no_verify_violation(sub: &str, branch: &str) -> Violation {
    Violation::always_blocking(
        "git.no_verify_bypass",
        format!("`git {sub} --no-verify` skips the client hooks on protected branch '{branch}'"),
        "do not bypass the hooks with --no-verify — fix the cause the gate flags, or land via the sanctioned path (PR / `codeflow integrate`)",
    )
}

// ---------------------------------------------------------------------------
// command parsing helpers
// ---------------------------------------------------------------------------

/// Tokenize a shell command segment, honoring single/double quotes and
/// backslash escapes (outside single quotes).
#[must_use]
pub fn shell_tokens(segment: &str) -> Vec<String> {
    shell_words(segment).into_iter().map(|w| w.text).collect()
}

/// One shell word after quote removal, with the length of its leading run of
/// unquoted, unescaped characters: a redirection operator only counts when it
/// was written there (`2>/dev/null` redirects, `'2>/dev/null'` is text).
struct ShellWord {
    text: String,
    unquoted_prefix: usize,
    /// Pattern or brace syntax outside quotes and escapes, including after
    /// a quoted prefix (`"some directory"/*(D)`).
    pattern: bool,
    /// Whether the shell fills in part of the word when the command runs: a
    /// `$` or a backtick outside single quotes and not escaped. A `$` in
    /// single quotes is text, as in a `sed` script's `$p` or `[^/]*$`.
    expands: bool,
    /// Whether such an expansion stands outside double quotes too, where
    /// the shell may split its value into several words or glob it.
    splits: bool,
    /// The word with its expansion provenance (TSK-1456): `text` with each
    /// ASCII character a quote or escape made literal replaced by its
    /// [`literal_mark`], and each `$` or backquote inside double quotes,
    /// which stays an expansion, by its [`quoted_live_mark`]. Every other
    /// character is as the shell reads it unquoted, so a brace, pattern or
    /// `=` reading of this form applies only to unquoted text.
    marked: String,
}

/// The first stand-in for an ASCII character a quote or escape makes
/// literal ([`ShellWord::marked`]): this code plus the character's own.
const LITERAL_MARK: u32 = 0xF_0000;

/// The first stand-in for a `$` or backquote inside double quotes, which
/// stays an expansion ([`ShellWord::marked`]).
const QUOTED_LIVE_MARK: u32 = 0xF_0080;

/// The stand-in for `c` made literal by a quote or escape; a character
/// past ASCII is never shell syntax, so it stays as written ([`unmarked_as`]).
fn literal_mark(c: char) -> char {
    if c.is_ascii() {
        char::from_u32(LITERAL_MARK + u32::from(c)).unwrap_or(c)
    } else {
        unmarked_as(c)
    }
}

/// `c`, read unquoted, in a marked word ([`ShellWord::marked`]). A written
/// character that falls among the stand-ins becomes U+FFFD, so no text a
/// command carries reads back as a quote mark or as the ASCII character a
/// stand-in names; like the character it replaces, U+FFFD is never shell
/// syntax.
fn unmarked_as(c: char) -> char {
    if (LITERAL_MARK..QUOTED_LIVE_MARK + 0x80).contains(&u32::from(c)) {
        char::REPLACEMENT_CHARACTER
    } else {
        c
    }
}

/// The stand-in for a `$` or backquote inside double quotes.
fn quoted_live_mark(c: char) -> char {
    char::from_u32(QUOTED_LIVE_MARK + u32::from(c)).unwrap_or(c)
}

/// The character a stand-in stands for, and whether it is a live `$` or
/// backquote inside double quotes; `None` for a character the shell reads
/// unquoted.
fn marked_char(c: char) -> Option<(char, bool)> {
    let n = u32::from(c);
    let ascii = |code: u32| char::from_u32(code).filter(char::is_ascii);
    if (QUOTED_LIVE_MARK..QUOTED_LIVE_MARK + 0x80).contains(&n) {
        ascii(n - QUOTED_LIVE_MARK).map(|c| (c, true))
    } else if (LITERAL_MARK..QUOTED_LIVE_MARK).contains(&n) {
        ascii(n - LITERAL_MARK).map(|c| (c, false))
    } else {
        None
    }
}

/// The text of a marked word ([`ShellWord::marked`]): every stand-in back
/// to its character.
pub(crate) fn unmarked(word: &str) -> String {
    word.chars()
        .map(|c| marked_char(c).map_or(c, |(c, _)| c))
        .collect()
}

/// Whether a marked word holds an expansion the shell fills in when the
/// command runs: an unquoted `$` or backquote, one inside double quotes,
/// or a substitution the segmenter lifted out. A `$` a quote or escape
/// made literal is text.
pub(crate) fn expands_marked(word: &str) -> bool {
    word.chars().any(|c| {
        matches!(c, '$' | '`' | '\u{1}' | '\u{2}') || marked_char(c).is_some_and(|(_, live)| live)
    })
}

/// A marked word as shell text that reads back as the same marked word
/// (TSK-1456): unquoted characters stay unquoted, so a brace, pattern or
/// `=` reading still applies to them, and each stand-in goes back inside
/// double quotes, escaped when it was literal. A reading built from words
/// as written keeps their provenance this way.
pub(crate) fn requote(word: &str) -> String {
    let mut out = String::new();
    let mut open = false;
    for c in word.chars() {
        match marked_char(c) {
            // A quote straight after an unquoted `$` would make `$"…"`,
            // which drops the `$`; a backslash keeps the character literal.
            Some((c, false)) if !open && out.ends_with('$') && c != '\n' => {
                out.push('\\');
                out.push(c);
            }
            Some((c, live)) => {
                if !open {
                    out.push('"');
                    open = true;
                }
                if !live && matches!(c, '$' | '`' | '"' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
            None => {
                if open {
                    out.push('"');
                    open = false;
                }
                out.push(c);
            }
        }
    }
    if open || out.is_empty() {
        if out.is_empty() {
            out.push('"');
        }
        out.push('"');
    }
    out
}

/// Words whose writing is not known, as marked words
/// ([`ShellWord::marked`]): every brace and comma read unquoted, as the
/// guard read them before it kept the writing (so a reading can only be
/// added), and every other character literal.
pub(crate) fn assumed_marks(words: &[String]) -> Vec<String> {
    words
        .iter()
        .map(|word| {
            word.chars()
                .map(|c| {
                    if matches!(c, '{' | '}' | ',') {
                        c
                    } else {
                        literal_mark(c)
                    }
                })
                .collect()
        })
        .collect()
}

/// Marked words ([`ShellWord::marked`]) as shell text ([`requote`]).
fn requote_words(words: &[String]) -> String {
    words
        .iter()
        .map(|word| requote(word))
        .collect::<Vec<_>>()
        .join(" ")
}

impl ShellWord {
    /// Whether the shell fills in part of this word (`$` or backtick outside
    /// single quotes, or a lifted substitution).
    fn fills(&self) -> bool {
        self.expands || has_substitution(&self.text)
    }

    /// Whether the shell passes this word as one argument holding exactly
    /// the text written ([`command_argv_literal`]).
    fn literal(&self) -> bool {
        let equals = self.unquoted_prefix > 0 && self.text.starts_with('=');
        !(self.pattern || self.splits || equals)
    }
}

/// Up to `max` digits of `radix` read from the front of `chars` without
/// consuming a non-digit: the value, or `None` when no digit follows.
fn take_digits(chars: &mut std::str::Chars<'_>, radix: u32, max: usize) -> Option<u32> {
    let mut value = None;
    for _ in 0..max {
        let Some(digit) = chars.clone().next().and_then(|c| c.to_digit(radix)) else {
            break;
        };
        chars.next();
        value = Some(value.unwrap_or(0) * radix + digit);
    }
    value
}

/// The text of an ANSI-C quoted string `$'...'`, read from after the opening
/// quote to the closing one, with the escapes bash and zsh decode: `\a \b \e
/// \E \f \n \r \t \v \\ \' \" \?`, octal `\NNN`, hex `\xHH`, `\uHHHH`,
/// `\UHHHHHHHH` and `\cX`. A byte above 0x7f reads as the character of that
/// number; a NUL is dropped. An unknown escape keeps its backslash.
pub(crate) fn ansi_c_text(chars: &mut std::str::Chars<'_>) -> String {
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == '\'' {
            break;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = chars.next() else {
            break;
        };
        let decoded = match e {
            'a' => Some('\u{7}'),
            'b' => Some('\u{8}'),
            'e' | 'E' => Some('\u{1b}'),
            'f' => Some('\u{c}'),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'v' => Some('\u{b}'),
            '\\' | '\'' | '"' | '?' => Some(e),
            'x' => take_digits(chars, 16, 2).map(|v| char::from_u32(v).unwrap_or('\u{fffd}')),
            'u' => take_digits(chars, 16, 4).map(|v| char::from_u32(v).unwrap_or('\u{fffd}')),
            'U' => take_digits(chars, 16, 8).map(|v| char::from_u32(v).unwrap_or('\u{fffd}')),
            '0'..='7' => {
                let mut v = e.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    let Some(d) = chars.clone().next().and_then(|c| c.to_digit(8)) else {
                        break;
                    };
                    chars.next();
                    v = v * 8 + d;
                }
                char::from_u32(v & 0xff)
            }
            'c' => chars
                .next()
                .map(|x| char::from_u32(u32::from(x) & 0x1f).unwrap_or('\0')),
            other => {
                out.push('\\');
                out.push(other);
                continue;
            }
        };
        match decoded {
            Some('\0') => {}
            Some(d) => out.push(d),
            // `\x` with no digit stays as written.
            None => {
                out.push('\\');
                out.push(e);
            }
        }
    }
    out
}

fn capture_array_initializer(chars: &mut std::str::Chars<'_>) -> String {
    let rest: Vec<char> = chars.clone().collect();
    let (body, end) = capture_word_group(&rest, 0);
    let mut array = format!("({body}");
    if rest.get(end.saturating_sub(1)) == Some(&')') {
        array.push(')');
    }
    for _ in 0..end {
        chars.next();
    }
    array
}

/// Characters that can introduce a shell pattern or brace expansion.
fn pattern_character(c: char) -> bool {
    matches!(
        c,
        '*' | '?' | '[' | '(' | ')' | '|' | '^' | '#' | '<' | '{' | '}' | '~'
    )
}

#[allow(clippy::too_many_lines)] // One pass of the shell's word and quote grammar.
fn shell_words(segment: &str) -> Vec<ShellWord> {
    let mut words = Vec::new();
    let mut cur = String::new();
    // `cur` with its provenance ([`ShellWord::marked`]).
    let mut marked = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut started = false;
    let mut prefix_open = true;
    let mut unquoted_prefix: usize = 0;
    let mut dollar_pending = false;
    let mut expands = false;
    let mut unquoted_expansions: usize = 0;
    let mut pattern = false;
    // Whether a quote or escape stands in the word before its first `=`:
    // the shell then takes no assignment, even from an empty quote, so that
    // `=` is marked literal ([`ShellWord::marked`], TSK-1456).
    let mut quoted = false;
    let mut equals = false;
    let mut chars = segment.chars();

    while let Some(c) = chars.next() {
        // A `$` just before this character, outside quotes: `$'...'` is
        // ANSI-C quoting and `$"..."` locale quoting, so the `$` is not text.
        let dollar = std::mem::take(&mut dollar_pending);
        match c {
            '\'' if dollar && !in_single && !in_double => {
                cur.pop();
                marked.pop();
                unquoted_expansions = unquoted_expansions.saturating_sub(1);
                if prefix_open {
                    unquoted_prefix = unquoted_prefix.saturating_sub(1);
                }
                let text = ansi_c_text(&mut chars);
                marked.extend(text.chars().map(literal_mark));
                cur.push_str(&text);
                started = true;
                prefix_open = false;
                quoted = true;
            }
            '"' if dollar && !in_single && !in_double => {
                cur.pop();
                marked.pop();
                unquoted_expansions = unquoted_expansions.saturating_sub(1);
                if prefix_open {
                    unquoted_prefix = unquoted_prefix.saturating_sub(1);
                }
                in_double = true;
                started = true;
                prefix_open = false;
                quoted = true;
            }
            '\'' if !in_double => {
                in_single = !in_single;
                started = true;
                prefix_open = false;
                quoted = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                started = true;
                prefix_open = false;
                quoted = true;
            }
            '\\' if !in_single => {
                // A backslash-newline is a line continuation: both vanish.
                // Inside double quotes a backslash escapes only `$`, a
                // backquote, `"` and `\`; before anything else it stays, so
                // a quoted Windows path such as "C:\Users\a" keeps its
                // separators, as the shell passes them.
                match chars.next() {
                    Some('\n') | None => {}
                    Some(next) => {
                        if in_double && !matches!(next, '$' | '`' | '"' | '\\') {
                            cur.push('\\');
                            marked.push(literal_mark('\\'));
                        }
                        cur.push(next);
                        marked.push(literal_mark(next));
                        started = true;
                        prefix_open = false;
                        quoted = true;
                        equals |= next == '=';
                    }
                }
            }
            '(' if !in_single && !in_double && cur.ends_with('=') => {
                // An array initializer is one assignment, not one operand
                // per element. Preserve it for the configuration diagnostic.
                let array = capture_array_initializer(&mut chars);
                cur.push_str(&array);
                marked.extend(array.chars().map(unmarked_as));
                expands |= array.contains(['$', '`']);
                unquoted_expansions += usize::from(array.contains(['$', '`']));
                if prefix_open {
                    unquoted_prefix += 1;
                }
                prefix_open = false;
                started = true;
            }
            // The shell splits words at its blanks (space, tab, newline); any
            // other whitespace, a no-break space included, is part of the word
            // (OS text rule, issue 79), so a protected name that holds one is
            // still compared whole.
            ' ' | '\t' | '\n' if !in_single && !in_double => {
                if started {
                    words.push(ShellWord {
                        text: std::mem::take(&mut cur),
                        unquoted_prefix,
                        pattern: std::mem::take(&mut pattern),
                        expands: std::mem::take(&mut expands),
                        splits: std::mem::take(&mut unquoted_expansions) > 0,
                        marked: std::mem::take(&mut marked),
                    });
                    started = false;
                }
                prefix_open = true;
                unquoted_prefix = 0;
                quoted = false;
                equals = false;
            }
            c => {
                cur.push(c);
                let quoted_name = c == '=' && quoted && !equals;
                equals |= c == '=';
                marked.push(
                    if in_single || (in_double && !matches!(c, '$' | '`')) || quoted_name {
                        literal_mark(c)
                    } else if in_double {
                        quoted_live_mark(c)
                    } else {
                        unmarked_as(c)
                    },
                );
                started = true;
                pattern |= !in_single && !in_double && pattern_character(c);
                if prefix_open && !in_single && !in_double {
                    unquoted_prefix += c.len_utf8();
                }
                dollar_pending = c == '$' && !in_single && !in_double;
                expands |= matches!(c, '$' | '`') && !in_single;
                unquoted_expansions +=
                    usize::from(matches!(c, '$' | '`') && !in_single && !in_double);
            }
        }
    }
    if started {
        words.push(ShellWord {
            text: cur,
            unquoted_prefix,
            pattern,
            expands,
            splits: unquoted_expansions > 0,
            marked,
        });
    }
    words
}

/// The shell words of `line` that hold any quoted part, as the shell joins
/// and decodes them: adjacent quoted pieces form one word
/// (`'.cla''ude/settings.json'`) and `$'...'` is decoded (TSK-302 review
/// round 9). A word written with no quote at all is left out.
pub(crate) fn quoted_shell_words(line: &str) -> Vec<String> {
    shell_words(line)
        .into_iter()
        .filter(|word| word.unquoted_prefix < word.text.len())
        .map(|word| word.text)
        .collect()
}

/// The argument vector the program receives: the segment's words without its
/// unquoted redirections (`2>&1`, `> out`, `<<EOF`, `<<< text`), which the
/// shell removes before the program runs. The integrity checks keep reading
/// the full token list, where a redirect is the evidence.
pub(crate) fn command_argv(segment: &str) -> Vec<String> {
    command_argv_patterns(segment).0
}

/// File sources of input redirections, excluding here-documents, here-strings
/// and descriptor duplication. Use the same quote provenance as command argv.
pub(crate) fn redirect_reads(segment: &str) -> Vec<(String, bool)> {
    let decoded = join_continuations(&decode_dollar_quotes(segment));
    let chars: Vec<char> = decoded.chars().collect();
    let mut sources = Vec::new();
    let (mut single, mut double) = (false, false);
    let mut at = 0;
    while let Some(&ch) = chars.get(at) {
        at += 1;
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => at += 1,
            '<' | '>' if !single && !double && chars.get(at) != Some(&'(') => {
                let (_, after) = redirect_operator(&chars, at - 1);
                let (target, end) = redirect_word(&chars, after);
                let op: String = chars[at - 1..after].iter().collect();
                if matches!(op.as_str(), "<" | "<>") {
                    let raw: String = chars[after..end].iter().collect();
                    let pattern = command_argv_patterns(&raw)
                        .1
                        .first()
                        .copied()
                        .unwrap_or(false);
                    sources.push((target, pattern));
                }
                at = end;
            }
            _ => {}
        }
    }
    sources
}

/// The same argument vector with the parser's expansion provenance for
/// each word. Keep these parallel vectors together when slicing launchers.
pub(crate) fn command_argv_patterns(segment: &str) -> (Vec<String>, Vec<bool>) {
    argv_words(segment)
        .into_iter()
        .map(|word| (word.text, word.pattern))
        .unzip()
}

/// The same argument vector with, for each word, whether the shell passes
/// it as one argument holding exactly the text written (TSK-380 review
/// round 1): no pattern or brace syntax outside quotes, no `$` or backtick
/// expansion outside double quotes, and no leading zsh `=` expansion. A
/// quoted expansion (`"$HOME/x"`) stays one word.
pub(crate) fn command_argv_literal(segment: &str) -> (Vec<String>, Vec<bool>) {
    argv_words(segment)
        .into_iter()
        .map(|word| {
            let literal = word.literal();
            (word.text, literal)
        })
        .unzip()
}

/// The same argument vector with each word's expansion provenance
/// ([`ShellWord::marked`], TSK-1456), parallel to the words.
pub(crate) fn command_argv_marked(segment: &str) -> (Vec<String>, Vec<String>) {
    argv_words(segment)
        .into_iter()
        .map(|word| (word.text, word.marked))
        .unzip()
}

/// The words of [`command_argv`] with their parse.
fn argv_words(segment: &str) -> Vec<ShellWord> {
    let words = shell_words(segment);
    let mut argv = Vec::with_capacity(words.len());
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        match redirect_operator_len(&word.text) {
            Some(len) if len <= word.unquoted_prefix => {
                if len == word.text.len() {
                    words.next(); // a bare operator: its target is the next word
                }
            }
            _ => argv.push(word),
        }
    }
    argv
}

/// Byte length of the redirection operator a word starts with: an optional
/// fd number, then `>`, `>>`, `>|`, `>&`, `<`, `<<`, `<<-`, `<<<`, `<>` or
/// `<&`; or a leading `&>`/`&>>`. `None` when the word is not a redirection.
fn redirect_operator_len(word: &str) -> Option<usize> {
    let chars: Vec<char> = word.chars().take(64).collect();
    if numeric_range_len(&chars).is_some() {
        return None;
    }
    if let Some(rest) = word.strip_prefix("&>") {
        return Some(if rest.starts_with('>') { 3 } else { 2 });
    }
    let fd = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    ["<<<", "<<-", ">>", ">|", ">&", "<<", "<>", "<&", ">", "<"]
        .iter()
        .find(|op| word[fd..].starts_with(**op))
        .map(|op| fd + op.len())
}

/// Skip leading `VAR=value` assignments; return `(program, args)`.
/// Resolve the *effective* program of a simple command, stripping the command
/// launchers an agent can hide it behind so the program is judged by what
/// actually runs, not the surface word: leading `VAR=val` assignments, the
/// `command`/`builtin` prefixes, and the `env` family (any path form, e.g.
/// `/usr/bin/env`, plus its leading `VAR=val` args). Returns the effective
/// program token and its arguments. This is a *general* normalization — the
/// same one the launderer scan uses — so it covers `env FOO=1 bash -c …`,
/// `command git …`, `/usr/bin/env git …`, etc., not an enumerated list.
pub(crate) fn strip_launchers(tokens: &[String]) -> Option<(&str, &[String])> {
    let (at, _) = launched_at(tokens)?;
    Some((tokens[at].as_str(), &tokens[at + 1..]))
}

/// [`strip_launchers`] as the index of the program word, with who read the
/// words just before it: [`Taker::Env`] after `env`'s words, else
/// [`Taker::Shell`]. Only assignments ([`leading_word`]) are skipped
/// (TSK-1456).
pub(crate) fn launched_at(tokens: &[String]) -> Option<(usize, Taker)> {
    launched_at_written(tokens, None)
}

/// [`launched_at`] with the words as written ([`ShellWord::marked`]),
/// parallel to `tokens`, so a word whose name or `=` a quote made literal
/// is not skipped as an assignment ([`leading_word_written`]).
pub(crate) fn launched_at_written(
    tokens: &[String],
    marks: Option<&[String]>,
) -> Option<(usize, Taker)> {
    let marks = marks.filter(|marks| marks.len() == tokens.len());
    let mut idx = 0;
    let mut taker = Taker::Shell;
    loop {
        // Skip leading VAR=val assignments.
        idx += match marks {
            Some(marks) => marks
                .get(idx..)
                .map_or(0, |rest| skip_leading_written(rest, taker)),
            None => tokens
                .get(idx..)
                .map_or(0, |rest| skip_leading(rest, taker)),
        };
        let t = tokens.get(idx)?.as_str();
        if is_prefix_launcher(t) {
            match skip_launcher_options(t, tokens, idx + 1) {
                Some(next) => {
                    idx = next;
                    taker = Taker::Shell;
                    continue;
                }
                // `command -v git` only looks the name up; nothing runs.
                None => return Some((idx, taker)),
            }
        }
        if basename(t) == "busybox"
            && tokens
                .get(idx + 1)
                .is_some_and(|a| is_shell(a) || matches!(a.as_str(), "ln" | "link" | "cp" | "dd"))
        {
            idx += 1;
            taker = Taker::Shell;
            continue;
        }
        if launcher_name(t) == "env" {
            // env's options and assignments, up to the wrapped command, read
            // by its full grammar ([`env_words`]).
            match env_words(tokens, idx + 1) {
                // `env -S 'cmd'` runs the command packed in that string,
                // which [`expand_commands`] reads as its own segments; the
                // string is never a program name.
                Ok(words) if words.split.is_some() => return None,
                Ok(words) => idx = words.end,
                // An option the grammar does not hold: skip option-shaped
                // words; [`launcher_effects`] refuses the launcher.
                Err(_) => {
                    idx += 1;
                    while tokens.get(idx).is_some_and(|a| {
                        a.starts_with('-') || leading_word(a, Taker::Env) == LeadingWord::Assignment
                    }) {
                        idx += 1;
                    }
                }
            }
            taker = Taker::Env;
            continue;
        }
        return Some((idx, taker));
    }
}

/// Whether `word` is a `timeout` duration: a number with an optional
/// fraction and an `s`, `m`, `h` or `d` unit.
fn is_duration(word: &str) -> bool {
    let number = word.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(word);
    let mut parts = number.splitn(2, '.');
    let whole = parts.next().unwrap_or("");
    let fraction = parts.next();
    !whole.is_empty()
        && whole.chars().all(|c| c.is_ascii_digit())
        && fraction.is_none_or(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_digit()))
}

/// The effects of the launchers in front of a command that change how it
/// runs (TSK-216 round 4): each directory `env -C DIR` or `env
/// --chdir[=]DIR` moves to, in order, and the first launcher word the
/// guard cannot read with certainty: an `env` option it does not know, an
/// `env -C` without a directory, or a `timeout` without a duration. `env
/// -S`, which packs the command into one word, ends this walk;
/// [`expand_commands`] reads the packed command as its own segments.
pub(crate) fn launcher_effects(tokens: &[String]) -> (Vec<&str>, Option<String>) {
    let mut dirs = Vec::new();
    let mut idx = 0;
    loop {
        idx += tokens
            .get(idx..)
            .map_or(0, |rest| skip_leading(rest, Taker::Shell));
        let Some(t) = tokens.get(idx).map(String::as_str) else {
            return (dirs, None);
        };
        let name = launcher_name(t);
        if is_prefix_launcher(t) {
            let Some(next) = skip_launcher_options(t, tokens, idx + 1) else {
                return (dirs, None);
            };
            if name == "timeout"
                && !tokens
                    .get(next.saturating_sub(1))
                    .is_some_and(|d| is_duration(d))
            {
                return (
                    dirs,
                    Some("`timeout` without a duration the guard can read".to_string()),
                );
            }
            idx = next;
            continue;
        }
        if name == "env" {
            match env_options(tokens, idx + 1, &mut dirs) {
                Ok(next) => idx = next,
                Err(why) => return (dirs, Some(why)),
            }
            continue;
        }
        return (dirs, None);
    }
}

/// What the words of an `env` launcher do, read by env's full option
/// grammar (GNU coreutils and BSD): short options alone, clustered
/// (`-iC DIR`) or with an attached value (`-CDIR`), long options and their
/// unique abbreviations with `=VALUE` or the next word, `--`, then
/// `NAME=VALUE` assignments (TSK-1002 review 03).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct EnvWords<'t> {
    /// The directory env moves to: the last `-C` or `--chdir`, from the
    /// directory env starts in. GNU and BSD env keep only the last one
    /// (TSK-1002 review 02, B4), so this holds at most one.
    pub(crate) dirs: Vec<&'t str>,
    /// The index of the word holding `-S` or `--split-string`, whose
    /// string env splits into the command it runs.
    pub(crate) split: Option<usize>,
    /// The index of the first word after the options and assignments: the
    /// command, or the word after a split option.
    pub(crate) end: usize,
}

/// env's long options, and whether each takes a value: required (`Some(true)`),
/// optional and only attached with `=` (`Some(false)`), or none (`None`).
const ENV_LONG: &[(&str, Option<bool>)] = &[
    ("argv0", Some(true)),
    ("block-signal", Some(false)),
    ("chdir", Some(true)),
    ("debug", None),
    ("default-signal", Some(false)),
    ("help", None),
    ("ignore-environment", None),
    ("ignore-signal", Some(false)),
    ("list-signal-handling", None),
    ("null", None),
    ("split-string", Some(true)),
    ("unset", Some(true)),
    ("version", None),
];

/// The long option `name` names, exactly or as an unambiguous
/// abbreviation, with whether it takes a value ([`ENV_LONG`]).
fn env_long_option(name: &str) -> Result<(&'static str, Option<bool>), &'static str> {
    if let Some(&exact) = ENV_LONG.iter().find(|(full, _)| *full == name) {
        return Ok(exact);
    }
    let matches: Vec<_> = ENV_LONG
        .iter()
        .filter(|(full, _)| !name.is_empty() && full.starts_with(name))
        .collect();
    match matches.as_slice() {
        [one] => Ok(**one),
        [] => Err("an option the guard does not read"),
        _ => Err("an abbreviation the guard cannot read"),
    }
}

/// Read an `env` launcher's words from `idx`. An option the grammar does
/// not know, an ambiguous abbreviation or a value-taking option without
/// its value is an error naming why, so a caller refuses instead of
/// guessing where the command starts or which directory it runs in.
pub(crate) fn env_words(tokens: &[String], mut idx: usize) -> Result<EnvWords<'_>, String> {
    let mut words = EnvWords::default();
    let assignment = |t: &str| leading_word(t, Taker::Env) == LeadingWord::Assignment;
    let mut options = true;
    while let Some(a) = tokens.get(idx).map(String::as_str) {
        if options && a == "--" {
            options = false;
            idx += 1;
            continue;
        }
        if options && a == "-" {
            // A lone `-` is `-i`.
            idx += 1;
            continue;
        }
        if options {
            if let Some(long) = a.strip_prefix("--") {
                let (name, value) = long
                    .split_once('=')
                    .map_or((long, None), |(n, v)| (n, Some(v)));
                let (full, takes) =
                    env_long_option(name).map_err(|why| format!("`env {a}`, {why}"))?;
                let value = match (takes, value) {
                    (None, Some(_)) => {
                        return Err(format!("`env {a}`, an option the guard does not read"))
                    }
                    (Some(true), None) => {
                        idx += 1;
                        Some(
                            tokens
                                .get(idx)
                                .ok_or_else(|| format!("`env {a}` without its value"))?
                                .as_str(),
                        )
                    }
                    (_, value) => value,
                };
                match full {
                    "chdir" => {
                        // env keeps only the last directory option.
                        words.dirs.clear();
                        words.dirs.extend(value);
                    }
                    "split-string" => {
                        // The end is the split string's own word when it
                        // is separate, as for `-S STRING`.
                        let attached = long.contains('=');
                        words.split = Some(if attached { idx } else { idx - 1 });
                        words.end = if attached { idx + 1 } else { idx };
                        return Ok(words);
                    }
                    _ => {}
                }
                idx += 1;
                continue;
            }
            if let Some(letters) = a.strip_prefix('-') {
                let at_option = idx;
                for (i, letter) in letters.char_indices() {
                    let tail = &letters[i + letter.len_utf8()..];
                    match letter {
                        'i' | '0' | 'v' => {}
                        'u' | 'C' | 'P' | 'a' | 'L' | 'U' | 'S' => {
                            let value = if tail.is_empty() {
                                idx += 1;
                                tokens
                                    .get(idx)
                                    .map(String::as_str)
                                    .ok_or_else(|| format!("`env {a}` without its value"))?
                            } else {
                                tail
                            };
                            if letter == 'C' {
                                words.dirs.clear();
                                words.dirs.push(value);
                            }
                            if letter == 'S' {
                                words.split = Some(at_option);
                                words.end = if tail.is_empty() { idx } else { idx + 1 };
                                return Ok(words);
                            }
                            break;
                        }
                        _ => return Err(format!("`env {a}`, an option the guard does not read")),
                    }
                }
                idx += 1;
                continue;
            }
        }
        if assignment(a) {
            idx += 1;
            continue;
        }
        break;
    }
    words.end = idx;
    Ok(words)
}

/// Walk the options and assignments of an `env` launcher from `idx`,
/// pushing each directory it moves to ([`env_words`]). Returns the index
/// of the command after them, or why the guard cannot read them.
fn env_options<'t>(
    tokens: &'t [String],
    idx: usize,
    dirs: &mut Vec<&'t str>,
) -> Result<usize, String> {
    let words = env_words(tokens, idx)?;
    dirs.extend(words.dirs);
    Ok(words.end)
}

/// The GNU programs Homebrew and other ports install with a `g` prefix
/// beside the platform tools (coreutils, findutils, GNU sed, gawk, GNU
/// patch, GNU grep and GNU time) whose plain names either guard judges.
/// The list is closed: an arbitrary `g`-prefixed program is not assumed to
/// be one of them (`grep` stays `grep`, `gunzip` never reads as `unzip`).
const GNU_PREFIXED: &[&str] = &[
    "cp", "mv", "ln", "link", "install", "tee", "dd", "truncate", "touch", "mkdir", "mktemp", "rm",
    "rmdir", "unlink", "chmod", "chown", "chgrp", "shred", "split", "csplit", "sort", "uniq",
    "timeout", "nice", "nohup", "stdbuf", "env", "chroot", "time", "cat", "head", "tail", "base64",
    "find", "xargs", "sed", "awk", "patch", "grep",
];

/// The GNU launchers among [`GNU_PREFIXED`]: the programs that run the
/// command after them.
pub(crate) const GNU_LAUNCHERS: &[&str] = &[
    "timeout", "nice", "nohup", "stdbuf", "time", "env", "xargs", "find",
];

/// The one name a program word is judged by in both guards: its base name,
/// or for a GNU program installed with a `g` prefix ([`GNU_PREFIXED`]:
/// `gsed`, `gfind`, `gxargs`, `gpatch`, `gtee`, `gtimeout`) the name
/// without it, so every check that reads the plain name reads the GNU one
/// too (TSK-406, SEC-406-24).
pub(crate) fn program_name(t: &str) -> &str {
    let name = basename(t);
    match name.strip_prefix('g') {
        Some(plain) if GNU_PREFIXED.contains(&plain) => plain,
        _ => name,
    }
}

/// The name a launcher word runs as ([`program_name`]), so the command
/// after a GNU-prefixed launcher is read as after the plain one (TSK-242
/// review round 15). [`gnu_prefixed`] tells the closed rule which it was.
pub(crate) fn launcher_name(t: &str) -> &str {
    program_name(t)
}

/// Whether `t` is a GNU-prefixed launcher name ([`launcher_name`]).
pub(crate) fn gnu_prefixed(t: &str) -> bool {
    let name = launcher_name(t);
    name != basename(t) && GNU_LAUNCHERS.contains(&name)
}

/// Zsh precommand modifiers shared by the shell readers.
pub(crate) fn is_shell_modifier(name: &str) -> bool {
    matches!(name, "noglob" | "nocorrect" | "-")
}

/// `true` for the launchers that run the simple command after them: the
/// `command`, `builtin` and `exec` builtins, `nohup`, `time` in its
/// program form (`/usr/bin/time`, `command time`), and `nice`, `timeout`,
/// `stdbuf`, `ionice`, `caffeinate` and `xcrun`, any path form, and the
/// GNU-prefixed names of the coreutils ones ([`launcher_name`]).
fn is_prefix_launcher(t: &str) -> bool {
    is_shell_modifier(t) || PREFIX_LAUNCHERS.contains(&launcher_name(t))
}

/// The prefix launchers [`is_prefix_launcher`] recognises by name. The exec
/// guard's lexer must know each as a wrapper too, which a test asserts.
pub(crate) const PREFIX_LAUNCHERS: &[&str] = &[
    "command",
    "builtin",
    "exec",
    "nohup",
    "time",
    "nice",
    "timeout",
    "stdbuf",
    "ionice",
    "caffeinate",
    "xcrun",
    "arch",
];

/// The programs [`launcher_commands`] reads a carried command from. The exec
/// guard's lexer must know each as a wrapper too, which a test asserts.
pub(crate) const COMMAND_CARRIERS: &[&str] = &[
    "flock", "script", "watch", "parallel", "setsid", "unbuffer", "xargs", "find",
];

/// Skip the options of a prefix launcher starting at `idx` and return the
/// index of the command it runs: `command -p`, `exec -c -l -a NAME`,
/// `time -p -o FILE`, and `--` for all. `None` when the options make
/// `command` only look the name up (`-v`, `-V`), so nothing after it runs.
/// Any other option is skipped, never read as "runs nothing": a launcher's
/// `--help` can be another option's value (`time --format --help git ...`),
/// so a non-executing form such as `nohup --help git push` is judged as the
/// command after it and may be refused, which fails closed.
fn skip_launcher_options(launcher: &str, tokens: &[String], mut idx: usize) -> Option<usize> {
    if is_shell_modifier(launcher) {
        return Some(idx);
    }
    let launcher = launcher_name(launcher);
    while let Some(a) = tokens.get(idx).map(String::as_str) {
        if a == "--" {
            // The options end; `timeout`'s duration still follows.
            idx += 1;
            break;
        }
        if !a.starts_with('-') || a.len() < 2 {
            break;
        }
        if launcher == "command" && a.contains(['v', 'V']) {
            return None;
        }
        // `xcrun --find tool` and `xcrun -f tool` only print a path.
        if launcher == "xcrun" && matches!(a, "-f" | "--find") {
            return None;
        }
        idx += 1 + usize::from(takes_next_word(launcher, a));
    }
    // `timeout [options] DURATION command`.
    if launcher == "timeout" {
        idx += 1;
    }
    Some(idx)
}

/// `true` when the option `a` takes the next word as its value: `exec -a
/// NAME` (a name attached as in `-aNAME` is its own value), `time -o FILE`
/// or `--output FILE` (`--output=FILE` carries its own), `nice -n N`,
/// `timeout -s SIG` or `-k DURATION`, `stdbuf -o MODE`, `ionice -c CLASS`,
/// `caffeinate -t SECONDS` and `xcrun --sdk SDK`.
fn takes_next_word(launcher: &str, a: &str) -> bool {
    let long_valued: &[&str] = match launcher {
        "time" => &["--output", "--format"],
        "timeout" => &["--signal", "--kill-after"],
        "nice" => &["--adjustment"],
        "stdbuf" => &["--input", "--output", "--error"],
        "ionice" => &["--class", "--classdata", "--pid", "--pgid", "--uid"],
        "xcrun" => &["--sdk", "--toolchain"],
        "arch" => &["-arch", "-e", "-d"],
        _ => &[],
    };
    if long_valued.contains(&a) {
        return true;
    }
    let Some(flags) = a.strip_prefix('-').filter(|f| !f.starts_with('-')) else {
        return false;
    };
    let valued: &[char] = match launcher {
        "exec" => &['a'],
        "time" => &['o', 'f'],
        "nice" => &['n'],
        "timeout" => &['s', 'k'],
        "stdbuf" => &['i', 'o', 'e'],
        "ionice" => &['c', 'n', 'p', 'P', 'u'],
        "caffeinate" => &['t', 'w'],
        _ => return false,
    };
    flags.find(valued).is_some_and(|at| at + 1 == flags.len())
}

/// Known shell names, including versioned and Windows executable spellings.
pub(crate) fn is_shell(name: &str) -> bool {
    if matches!(
        name.to_ascii_lowercase().trim_end_matches(".exe"),
        "pwsh" | "powershell"
    ) {
        return true;
    }
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-'));
    matches!(
        name,
        "bash"
            | "rbash"
            | "sh"
            | "zsh"
            | "dash"
            | "ksh"
            | "mksh"
            | "lksh"
            | "oksh"
            | "posh"
            | "yash"
            | "fish"
            | "ash"
            | "csh"
            | "tcsh"
            | "pwsh"
            | "powershell"
            | "cmd"
    )
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The arguments `program` gives Git, `git` itself left out: a `git` call's
/// own arguments, or `git-<verb>` read as `<verb>` and its arguments.
/// `None` for any other program.
pub(crate) fn git_arguments(program: &str, args: &[String]) -> Option<Vec<String>> {
    runners::arguments(program, args)
}

/// Whether `word` has the shape of a Git revision with an operator
/// (`HEAD~1`, `a^..b`, `main@{1}`), with no shell pattern or expansion.
pub(crate) fn revision_word(word: &str) -> bool {
    runners::revision_operand(word)
}

/// Find the git subcommand, skipping global flags (`git -C path commit …`).
pub(crate) fn git_subcommand(args: &[String]) -> Option<(&str, &[String])> {
    let mut idx = 0;
    while idx < args.len() {
        let t = &args[idx];
        if GLOBAL_VALUE_OPTIONS.contains(&t.as_str()) {
            idx += 2;
        } else if t.starts_with('-') {
            idx += 1;
        } else {
            return Some((t.as_str(), &args[idx + 1..]));
        }
    }
    None
}

/// The branch a `git checkout`/`git switch` lands on, when determinable. A
/// branch followed by paths (`git checkout feat/x -- f`) restores files and
/// stays on the current branch.
fn checkout_target(rest: &[String]) -> Option<String> {
    let mut iter = rest.iter();
    while let Some(t) = iter.next() {
        match t.as_str() {
            "-b" | "-B" | "-c" | "-C" => return iter.next().cloned(),
            "--detach" | "--" => return None,
            s if s.starts_with('-') => {}
            s => {
                let paths_follow = iter.any(|t| t == "--" || !t.starts_with('-'));
                return (!paths_follow).then(|| s.to_string());
            }
        }
    }
    None
}

/// Parsed `git push` intent.
struct PushIntent {
    force: bool,
    /// Remote branch names being updated.
    updates: Vec<String>,
    /// Remote branch names being deleted.
    deletions: Vec<String>,
    /// `--all`, `--mirror`, or a wildcard refspec (`refs/heads/*`, `*:*`): the
    /// push reaches every branch on the remote, so any protected branch is in
    /// scope regardless of the explicit target list.
    touches_all_branches: bool,
    /// `--mirror`: also *deletes* remote branches absent locally.
    mirror: bool,
}

fn parse_push(rest: &[String], current_branch: &str) -> PushIntent {
    let mut force = false;
    let mut delete_mode = false;
    let mut all = false;
    let mut mirror = false;
    let mut positional: Vec<&str> = Vec::new();

    // Read the options the way git does, so an abbreviated `--forc` or
    // `--del` is the option it stands for and a value is never read as a flag.
    let parsed = parse_options(rest, &GIT_PUSH_OPTIONS);
    for (name, _) in &parsed.long {
        match *name {
            "--force" | "--force-with-lease" => force = true,
            "--delete" => delete_mode = true,
            "--all" | "--branches" => all = true,
            "--mirror" => {
                mirror = true;
                force = true; // a mirror force-updates refs to match local
            }
            _ => {}
        }
    }
    if parsed.has_short(&['f']) {
        force = true;
    }
    if parsed.has_short(&['d']) {
        delete_mode = true;
    }
    positional.extend(parsed.operands.iter().copied());

    let mut updates = Vec::new();
    let mut deletions = Vec::new();

    // positional[0] is the remote; the rest are refspecs.
    let refspecs = if positional.len() > 1 {
        &positional[1..]
    } else {
        &[][..]
    };

    // A wildcard refspec (`refs/heads/*:refs/heads/*`, `*:*`, `+refs/heads/*`)
    // fans out across branches just like `--all`/`--mirror`.
    let wildcard_refspec = refspecs.iter().any(|s| s.contains('*'));
    let touches_all_branches = all || mirror || wildcard_refspec;

    if refspecs.is_empty() {
        // `git push` / `git push origin`: updates the current branch.
        if !current_branch.is_empty() {
            let list = if delete_mode {
                &mut deletions
            } else {
                &mut updates
            };
            list.push(current_branch.to_string());
        }
    } else {
        for spec in refspecs {
            let spec = spec.strip_prefix('+').map_or(*spec, |s| {
                force = true;
                s
            });
            if delete_mode {
                deletions.push(normalize_ref(spec, current_branch));
                continue;
            }
            if let Some((src, dst)) = spec.split_once(':') {
                if src.is_empty() {
                    deletions.push(normalize_ref(dst, current_branch));
                } else {
                    updates.push(normalize_ref(dst, current_branch));
                }
            } else {
                updates.push(normalize_ref(spec, current_branch));
            }
        }
    }

    PushIntent {
        force,
        updates,
        deletions,
        touches_all_branches,
        mirror,
    }
}

/// Strip `refs/heads/`, resolve `HEAD` to the current branch.
fn normalize_ref(name: &str, current_branch: &str) -> String {
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    if name == "HEAD" {
        current_branch.to_string()
    } else {
        name.to_string()
    }
}

/// Extract the value of a flag (`--body x`, `--body=x`, `-b x`).
fn flag_value<'a>(args: &'a [&'a str], names: &[&str]) -> Option<&'a str> {
    let mut idx = 0;
    while idx < args.len() {
        let t = args[idx];
        for n in names {
            if t == *n {
                return args.get(idx + 1).copied();
            }
            if let Some(v) = t.strip_prefix(&format!("{n}=")) {
                return Some(v);
            }
        }
        idx += 1;
    }
    None
}

#[cfg(test)]
mod owned_fixture {
    use super::*;

    // Injected contexts judge commands in an owned, unborn repository before
    // its first fetch. The configured origin lets fetch commands be judged too.
    // Tests of actual refs and policy use evaluate_report_at with their own
    // populated fixtures. Never consult this source checkout.
    pub(super) fn evaluate_report(command: &str, context: &GuardContext<'_>) -> Evaluation {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init_opts(
            dir.path(),
            git2::RepositoryInitOptions::new().initial_head("main"),
        )
        .unwrap();
        let origin = dir.path().join("origin.git");
        git2::Repository::init_bare(&origin).unwrap();
        repo.remote("origin", origin.to_str().unwrap()).unwrap();
        evaluate_report_at(command, context, dir.path())
    }

    pub(super) fn evaluate(command: &str, context: &GuardContext<'_>) -> Vec<Violation> {
        evaluate_report(command, context).violations
    }
}

#[cfg(test)]
mod registry_guard_tests {
    use super::owned_fixture::evaluate;
    use super::*;

    fn verdict(command: &str) -> Vec<Violation> {
        let policy = GitPolicy::default();
        let ctx = GuardContext {
            policy: &policy,
            current_branch: "task/TSK-101-id-registry",
            integrate_token: false,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        };
        evaluate(command, &ctx)
            .into_iter()
            .filter(|v| v.rule == "registry.append_only")
            .collect()
    }

    #[test]
    fn registry_deletion_force_and_no_verify_are_refused() {
        for command in [
            "git push origin --delete codeflow/registry",
            "git push origin :codeflow/registry",
            "git push origin :refs/heads/codeflow/registry",
            "git push --force origin codeflow/registry",
            "git push origin +codeflow/registry",
            "git push -f origin abc123:refs/heads/codeflow/registry",
            "git push --force-with-lease origin codeflow/registry",
            "git push --mirror origin",
            "git push --force --all origin",
            "git push --no-verify origin codeflow/registry",
            "git update-ref refs/remotes/origin/codeflow/registry abc123",
            "git update-ref -d refs/remotes/origin/codeflow/registry",
        ] {
            let found = verdict(command);
            assert!(!found.is_empty(), "{command} must be refused");
            assert!(
                found.iter().all(|v| v.level == PolicyLevel::Block),
                "{command}"
            );
        }
    }

    #[test]
    fn plain_registry_pushes_and_other_branches_pass() {
        for command in [
            "git push origin codeflow/registry",
            "git push origin abc123:refs/heads/codeflow/registry",
            "git push --force-with-lease origin task/TSK-101-id-registry",
            "git fetch origin refs/heads/codeflow/registry:refs/remotes/origin/codeflow/registry",
            "git update-ref refs/heads/codeflow/registry abc123",
        ] {
            assert!(
                verdict(command).is_empty(),
                "{command} must pass the registry rule"
            );
        }
    }
}

/// Unquoted shell separators. Other whitespace belongs to the word.
pub(crate) fn shell_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

#[cfg(test)]
mod tests {
    /// TSK-1002 Fable review 16: a `^` after a literal part of its
    /// component matches only names that start with that part.
    #[test]
    fn a_caret_after_a_literal_part_reads_that_part_as_a_prefix() {
        assert!(!conservative_glob("HEAD^"));
        assert!(!conservative_glob("main^2"));
        // Fable review 17: a leading `^` is any name in its one directory.
        assert!(!conservative_glob("^README.md"));
        assert!(!conservative_glob("docs/^x"));
        assert!(has_glob("^main"));
        assert!(shell_pattern("^main").matches("README.md"));
        assert!(has_glob("HEAD^"));
        assert!(shell_pattern("id^").matches("id_rsa"));
        assert!(!shell_pattern("HEAD^").matches("id_rsa"));
        assert!(shell_pattern("HEAD^").matches("HEAD"));
        assert!(!shell_pattern("HEAD~^").matches("README.md"));
        assert!(shell_pattern("^x").matches("id_rsa"));
    }

    #[cfg(unix)]
    #[test]
    fn glob_leaf_read_failure_is_not_an_empty_expansion() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::os::unix::fs::symlink("entry-loop", root.join("entry-loop")).unwrap();
        let paths = super::glob_paths("entry*/child", root, root).ok();
        let refusal = super::line_names("python3 tool.py entry*/child", root, root);
        assert!(
            paths.is_none() && refusal.is_some(),
            "unreadable leaf: paths={paths:?}, refusal={refusal:?}"
        );
    }

    /// SEC-406-24: one closed GNU normaliser for every program-name match.
    #[test]
    fn program_name_maps_closed_gnu_names_only() {
        for (word, name) in [
            ("gsed", "sed"),
            ("/opt/homebrew/bin/gsed", "sed"),
            ("gfind", "find"),
            ("gxargs", "xargs"),
            ("gpatch", "patch"),
            ("gawk", "awk"),
            ("gtee", "tee"),
            ("gtimeout", "timeout"),
            ("sed", "sed"),
            ("grep", "grep"),
            ("ggrep", "grep"),
            ("gzip", "gzip"),
            ("gunzip", "gunzip"),
            ("git", "git"),
            ("gtar", "gtar"),
        ] {
            assert_eq!(super::program_name(word), name, "{word}");
        }
        assert!(super::gnu_prefixed("gtimeout"));
        assert!(!super::gnu_prefixed("gsed"));
        assert!(!super::gnu_prefixed("timeout"));
    }

    #[test]
    fn verbatim_drive_prefix_is_not_a_wildcard() {
        // Exercise the Windows lexical reader on every host, before any
        // platform-specific filesystem operation or path comparison.
        for word in [r"\\?\C:\repo", r"\\?\c:\repo\src\app.py"] {
            let body = super::windows_pattern_body(word);
            assert!(!super::has_glob(body), "{word}");
        }
        for word in [
            r"\\?\C:\repo\?",
            r"\\?\C:\repo\.*",
            r"\\?\C:\repo\[ab]",
            r"\\?\C:\repo\**",
            r"\\?\C:\repo\*(D)",
            r"\\?\C:relative",
            r"prefix\\?\C:\repo",
        ] {
            assert!(super::has_glob(super::windows_pattern_body(word)), "{word}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_glob_starts_at_its_literal_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let src = crate::portable_path::without_verbatim(root.clone()).join("src");
        std::fs::create_dir(&src).unwrap();
        let file = src.join("app.py");
        std::fs::write(&file, "").unwrap();
        for suffix in [r"src\*.py", r"src\**", "src/*.py", "src/**"] {
            let word = format!(r"{}\{suffix}", root.display());
            let glob = super::WordGlob::new(&word, &root);
            assert_eq!(glob.prefix(), src, "{word}");
            let paths = glob.expand().unwrap();
            assert!(paths.contains(&file), "{word}: {paths:?}");
            assert!(
                paths.iter().all(|p| p.starts_with(&src)),
                "{word}: {paths:?}"
            );
        }
    }

    #[test]
    fn disk_case_inspects_names_without_opening_structural_roots() {
        use std::path::{Component, Path};
        // Model a platform that cannot open a structural prefix as a file.
        // Windows canonical temp paths start with a verbatim drive prefix;
        // it is not a complete directory until the root separator is added.
        let path = Path::new("/repo/src/notes.txt");
        let mut inspected = Vec::new();
        let result = super::integrity_disk_case_with(path, |part| {
            if !matches!(part.components().next_back(), Some(Component::Normal(_))) {
                return Err("structural path is not a directory entry".to_string());
            }
            inspected.push(part.clone());
            Ok(())
        });
        assert_eq!(result.unwrap(), path);
        assert_eq!(inspected.len(), 3);
    }

    #[test]
    fn disk_case_keeps_unreadable_enforcement_names_as_errors() {
        let error = super::integrity_disk_case_with(
            std::path::Path::new("/repo/.codeflow/policy.json"),
            |part| {
                if part.ends_with(".codeflow") {
                    Err("cannot read enforcement directory".to_string())
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert_eq!(error, "cannot read enforcement directory");
    }

    #[cfg(windows)]
    #[test]
    fn disk_case_resolves_verbatim_temp_paths_and_keeps_patterns() {
        let temp = tempfile::tempdir().unwrap();
        let verbatim = temp.path().canonicalize().unwrap();
        let plain = crate::portable_path::canonicalize(temp.path()).unwrap();
        std::fs::create_dir(verbatim.join("src")).unwrap();
        for suffix in ["", "src", "src/*.py", "${arr[*]}", "missing/notes.txt"] {
            assert_eq!(
                super::integrity_disk_case(&verbatim.join(suffix)).unwrap(),
                plain.join(suffix),
                "{suffix}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn disk_case_preserves_windows_short_name_resolution() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("Long directory name for path case");
        std::fs::create_dir(&directory).unwrap();
        let long: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the input is terminated; a null output queries the size.
        let size = unsafe { GetShortPathNameW(long.as_ptr(), std::ptr::null_mut(), 0) };
        assert!(size > 0, "{}", std::io::Error::last_os_error());
        let mut short = vec![0; size as usize];
        // SAFETY: the output has the exact size returned by the first call.
        let written = unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), size) };
        assert!(written > 0 && written < size);
        short.truncate(written as usize);
        let short = PathBuf::from(std::ffi::OsString::from_wide(&short));
        // Volumes with short names disabled return the long spelling. Both
        // spellings must resolve; an enabled 8.3 alias exercises that path.
        assert_eq!(
            super::integrity_disk_case(&short).unwrap(),
            crate::portable_path::canonicalize(&directory).unwrap()
        );
        assert_eq!(
            crate::portable_path::guard_path(&short.join("prospective-file")).unwrap(),
            crate::portable_path::canonicalize(&directory)
                .unwrap()
                .join("prospective-file")
        );
    }

    use super::owned_fixture::{evaluate, evaluate_report};
    // R22-GUARD-TESTS-BEGIN
    #[cfg(unix)]
    #[test]
    fn r22_recursive_glob_reader_error_refuses() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("broken")).unwrap();
        let args = vec!["-R".to_string(), "uchg".to_string(), "*(D)".to_string()];
        let result = recursive_change_violation(
            "chflags",
            &args,
            PolicyLevel::Block,
            dir.path(),
            dir.path(),
            "chflags -R uchg *(D)",
        );
        assert!(result.is_some(), "an unreadable glob must refuse");
        assert!(worktree_delete_check(
            "rm",
            &["*(D)"],
            PolicyLevel::Block,
            dir.path(),
            dir.path(),
            "rm -rf *(D)",
            None
        )
        .is_some());
        std::fs::remove_file(dir.path().join("broken")).unwrap();
        assert!(recursive_change_violation(
            "chflags",
            &args,
            PolicyLevel::Block,
            dir.path(),
            dir.path(),
            "chflags -R uchg *(D)"
        )
        .is_none());
        assert_eq!(
            resolve_targets("absent*", dir.path(), "").unwrap(),
            Some(vec![])
        );
    }

    #[cfg(unix)]
    #[test]
    fn r22_target_environment_decode_error_refuses() {
        use std::os::unix::ffi::OsStrExt;
        const CHILD: &str = "CODEFLOW_R22_TARGET_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let dir = tempfile::tempdir().unwrap();
            assert!(resolve_targets("$CODEFLOW_R22_BAD_TARGET", dir.path(), "").is_err());
            let args = vec![
                "-R".to_string(),
                "uchg".to_string(),
                "$CODEFLOW_R22_BAD_TARGET".to_string(),
            ];
            assert!(recursive_change_violation(
                "chflags",
                &args,
                PolicyLevel::Block,
                dir.path(),
                dir.path(),
                "chflags -R uchg $CODEFLOW_R22_BAD_TARGET"
            )
            .is_some());
            assert!(
                resolve_targets("$CODEFLOW_R22_ABSENT_TARGET", dir.path(), "")
                    .unwrap()
                    .is_none()
            );
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hooks::git_guard::tests::r22_target_environment_decode_error_refuses",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env(
                "CODEFLOW_R22_BAD_TARGET",
                std::ffi::OsStr::from_bytes(b"bad\xff"),
            )
            .env_remove("CODEFLOW_R22_ABSENT_TARGET")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[cfg(unix)]
    #[test]
    fn r22_enforcement_discovery_error_refuses() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join(".git")).unwrap();
        assert!(in_enforcement_dir(dir.path()).is_err());
        let command = format!("{}/$unknown", dir.path().display());
        assert!(token_integrity_path_spelled(&command, dir.path(), dir.path()).is_some());
        std::fs::remove_file(dir.path().join(".git")).unwrap();
        assert!(!in_enforcement_dir(dir.path()).unwrap());
        assert!(!in_enforcement_dir(&dir.path().join("absent")).unwrap());
    }

    #[test]
    fn r22_pr_body_policy_characters_alone_requires_readable_file() {
        let policy = GitPolicy {
            ai_attribution: PolicyLevel::Off,
            commit_emoji: PolicyLevel::Off,
            policy_characters: PolicyLevel::Block,
            ..default_policy()
        };
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.md");
        let mut found = Vec::new();
        check_gh_pr_body(
            &["--body-file", missing.to_str().unwrap()],
            &policy,
            &mut found,
        );
        assert!(blocks(&found));
        found.clear();
        check_gh_pr_body(&[], &policy, &mut found);
        assert!(
            found.is_empty(),
            "no body-file option does not require a file"
        );
        std::fs::write(&missing, "Plain body.").unwrap();
        check_gh_pr_body(
            &["--body-file", missing.to_str().unwrap()],
            &policy,
            &mut found,
        );
        assert!(found.is_empty());
    }

    #[test]
    fn r22_unresolved_target_refuses_with_session_protection_off() {
        let dir = tempfile::tempdir().unwrap();
        let policy = GitPolicy {
            protected_branches: vec![],
            commit_to_protected: PolicyLevel::Off,
            root_checkout_commits: PolicyLevel::Off,
            ..default_policy()
        };
        let missing = |_: &Retarget<'_>| None;
        let context = ctx_with_dir_branch(&policy, "feat/x", &missing);
        for command in ["git -C . commit -m x", "git -C . switch topic"] {
            let result = evaluate_report_at(command, &context, dir.path());
            assert!(
                result
                    .violations
                    .iter()
                    .any(|v| v.rule == "git.policy_authority" && v.level == PolicyLevel::Block),
                "{command}: {:?}",
                result.violations
            );
        }
        assert!(evaluate_report_at("git -C . status", &context, dir.path())
            .violations
            .is_empty());
        let readable = |_: &Retarget<'_>| same_repo("feat/x");
        let context = ctx_with_dir_branch(&policy, "feat/x", &readable);
        git2::Repository::init(dir.path()).unwrap();
        assert!(
            evaluate_report_at("git -C . commit -m x", &context, dir.path())
                .violations
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn r22_home_unset_reaches_bash_home() {
        const CHILD: &str = "CODEFLOW_R22_HOME_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let output = std::process::Command::new("/bin/bash")
                .args(["--noprofile", "--norc", "-c", "printf '%s' ~"])
                .output()
                .unwrap();
            assert!(output.status.success());
            let expected = PathBuf::from(String::from_utf8(output.stdout).unwrap());
            let dir = tempfile::tempdir().unwrap();
            let mut run = RunDirs {
                dirs: vec![dir.path().to_path_buf()],
                unknown: None,
                home: crate::portable_path::user_home(),
            };
            assert_eq!(reach_dirs("~", &mut run), vec![expected.clone()]);
            assert_eq!(
                integrity_shell_path("~/ordinary", dir.path()),
                expected.join("ordinary")
            );
            assert!(run.unknown.is_none());
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hooks::git_guard::tests::r22_home_unset_reaches_bash_home",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("HOME")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    /// TSK-1258 sweep: a `find` starting point whose braces cannot all be
    /// read refuses with its cause, never reads as the unexpanded word.
    #[test]
    fn find_start_with_unreadable_braces_refuses_with_its_cause() {
        let dir = std::env::temp_dir();
        let word = format!("{}x{}", "{".repeat(100_000), "}".repeat(100_000));
        let args = vec![word, "-name".to_string(), "a".to_string()];
        let violation = find_action_violation(&args, PolicyLevel::Block, &dir, &dir, "find x")
            .expect("an unreadable starting point refuses");
        assert!(
            violation
                .message
                .contains("a brace expansion in a starting point is too large"),
            "{}",
            violation.message
        );
    }

    /// TSK-1258 sibling sweep: brace expansion stays bounded on a long word.
    /// Unmatched `{` once cost a scan to the end of the word each, and a
    /// chain of single-word groups recursed once per group.
    #[test]
    fn brace_expansion_stays_bounded_on_long_words() {
        let started = std::time::Instant::now();
        // Unmatched `{` inside the length bound read as text, in one pass.
        let unmatched = "{".repeat(BRACE_WORD_BYTES);
        assert_eq!(brace_expand(&unmatched), Some(vec![unmatched.clone()]));
        // Past the length bound a word cannot be read: a refusal, at once,
        // for unmatched braces and for nested balanced ones (each group's
        // interior was scanned again for every group inside it).
        assert_eq!(brace_expand(&"{".repeat(200_000)), None);
        let nested = format!("{}x{}", "{".repeat(100_000), "}".repeat(100_000));
        assert_eq!(brace_expand(&nested), None);
        assert_eq!(brace_expand(&"{1..1}".repeat(BRACE_DEPTH_LIMIT + 1)), None);
        assert_eq!(
            brace_expand("a{b,c}d"),
            Some(vec!["abd".into(), "acd".into()])
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "brace expansion took {:?}",
            started.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn r22_missing_working_directory_refuses() {
        const CHILD: &str = "CODEFLOW_R22_CWD_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let dir = tempfile::tempdir().unwrap();
            std::env::set_current_dir(dir.path()).unwrap();
            std::fs::remove_dir(dir.path()).unwrap();
            let policy = default_policy();
            let result = super::evaluate_report("git status", &ctx(&policy, "feat/x"));
            assert!(result
                .violations
                .iter()
                .any(|v| v.level == PolicyLevel::Block
                    && v.message.contains("cannot read the working directory")));
            return;
        }
        let policy = default_policy();
        assert!(evaluate_report("git status", &ctx(&policy, "feat/x"))
            .violations
            .is_empty());
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hooks::git_guard::tests::r22_missing_working_directory_refuses",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    #[test]
    fn r22_target_identity_error_is_unresolved() {
        let dir = tempfile::tempdir().unwrap();
        real_repo(dir.path(), "feat/x");
        let missing_common = dir.path().join("missing-common");
        let spec = Retarget {
            path: ".",
            git_dir: false,
        };
        assert!(read_target(dir.path(), Some(&missing_common), &spec).is_none());
        assert!(read_target(dir.path(), None, &spec).is_some());
        assert!(
            read_target(dir.path(), Some(&dir.path().join(".git")), &spec)
                .unwrap()
                .policy
                .is_none()
        );
    }
    // R22-GUARD-TESTS-END

    #[cfg(unix)]
    #[test]
    fn r20_empty_branch_answer_refuses() {
        use std::os::unix::fs::PermissionsExt as _;
        const CHILD: &str = "CODEFLOW_R20_BRANCH_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let root = tempfile::tempdir().unwrap();
            assert!(super::read_branch_name(root.path(), None, "topic").is_err());
            return;
        }
        let programs = tempfile::tempdir().unwrap();
        let stub = programs.path().join("git");
        std::fs::write(&stub, "#!/bin/sh\nprintf '\\n'\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700)).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hooks::git_guard::tests::r20_empty_branch_answer_refuses",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("PATH", programs.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    #[test]
    fn r19_glob_dangling_descendant_is_unproven() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tree")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("tree/broken"))
            .unwrap();
        assert_eq!(
            super::every_path_below_with_limit(
                &dir.path().join("tree"),
                &mut 0,
                super::GLOB_ENTRY_LIMIT
            ),
            Err(super::GlobStop::Unreadable)
        );
        assert!(super::glob_reach("tree/*(D)", dir.path(), dir.path()).is_some());
        assert!(super::glob_directory(&dir.path().join("missing"))
            .unwrap()
            .is_none());
    }

    #[cfg(unix)]
    #[test]
    fn r18_root_dot_pattern_dangling_parent_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("broken");
        std::os::unix::fs::symlink(dir.path().join("missing"), &link).unwrap();
        assert_eq!(
            super::root_dot_pattern_target(&link.join(".*")),
            Some("repository root pattern (cannot read directory)")
        );
        assert_eq!(
            super::root_dot_pattern_target(&dir.path().join("missing/.*")),
            None
        );
    }

    #[test]
    fn r17_root_pattern_under_absent_directory_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        assert!(root_dot_pattern_target(&dir.path().join("absent/.*")).is_none());
        assert!(root_dot_pattern_target(&dir.path().join(".*")).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn r17_root_pattern_under_unreadable_directory_refuses() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("closed");
        std::fs::create_dir_all(parent.join("child")).unwrap();
        let original = std::fs::metadata(&parent).unwrap().permissions();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o0)).unwrap();
        let probe = parent.join("child").canonicalize();
        let target = root_dot_pattern_target(&parent.join("child/.*"));
        std::fs::set_permissions(&parent, original).unwrap();
        match probe {
            Ok(_) => eprintln!("EACCES directory probe unavailable under this test identity"),
            Err(error) => {
                assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                assert_eq!(
                    target,
                    Some("repository root pattern (cannot read directory)")
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn r15_extra_unreadable_root_pattern_is_unproven() {
        use std::os::unix::ffi::OsStringExt;
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let path = dir
            .path()
            .join(std::ffi::OsString::from_vec(b".[\xff]*".to_vec()));
        assert!(root_dot_pattern_target(&path).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn r16_cd_keeps_a_quote_in_the_dequoted_directory_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git2::Repository::init(&root).unwrap();
        std::fs::create_dir(root.join("safe'")).unwrap();
        std::os::unix::fs::symlink("../.git/config", root.join("safe'/link")).unwrap();
        let policy = GitPolicy::default();
        let report = evaluate_report_at(
            "cd \"safe'\"; printf x > link",
            &ctx(&policy, "task/local"),
            &root,
        );
        assert!(blocks(&report.violations), "{:?}", report.violations);
    }

    #[cfg(unix)]
    #[test]
    fn r16_sed_unreadable_script_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git2::Repository::init(&root).unwrap();
        std::os::unix::fs::symlink(".git/config", root.join("link")).unwrap();
        std::fs::write(root.join("script.sed"), b"# caf\xe9\nw link\n").unwrap();
        let policy = GitPolicy::default();
        let report = evaluate_report_at(
            "sed -f script.sed in.txt",
            &ctx(&policy, "task/local"),
            &root,
        );
        assert!(blocks(&report.violations), "{:?}", report.violations);
    }

    #[cfg(unix)]
    #[test]
    fn r16_sed_oversized_script_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git2::Repository::init(&root).unwrap();
        std::os::unix::fs::symlink(".git/config", root.join("link")).unwrap();
        let mut script = vec![b'#'; 65 * 1024];
        script.extend_from_slice(b"\nw link\n");
        std::fs::write(root.join("script.sed"), script).unwrap();
        let policy = GitPolicy::default();
        let report = evaluate_report_at(
            "sed -f script.sed in.txt",
            &ctx(&policy, "task/local"),
            &root,
        );
        assert!(blocks(&report.violations), "{:?}", report.violations);
    }

    #[test]
    fn r16_sed_shared_limit_refuses_even_without_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.sed");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(SED_SCRIPT_LIMIT + 1)
            .unwrap();
        assert!(matches!(
            read_sed_script("large.sed", dir.path()),
            SedRead::Unreadable { why, .. } if why.contains("limit")
        ));
        let policy = GitPolicy::default();
        let report = evaluate_report_at(
            "sed -f large.sed in.txt",
            &ctx(&policy, "task/local"),
            dir.path(),
        );
        assert!(blocks(&report.violations), "{:?}", report.violations);
    }

    #[test]
    fn r15_owned_sed_keeps_carriage_return_in_write_operand() {
        let SedRead::Read(paths) =
            sed_script_writes(&["w notes.md\r\nw other.md".into()], Path::new("."))
        else {
            panic!("inline script")
        };
        assert!(paths.contains(&"notes.md\r".to_string()), "{paths:?}");
        assert!(!paths.contains(&"notes.md".to_string()), "{paths:?}");
    }

    #[test]
    fn r15_environment_alias_is_refused_by_git_guard() {
        for command in [
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.ship GIT_CONFIG_VALUE_0='push origin release' git ship",
            "GIT_CONFIG_PARAMETERS=\"'alias.ship=push origin release'\" git ship",
        ] {
            let result = report(command, "task/work");
            assert!(blocks(&result.violations), "{command}: {:?}", result.violations);
            assert!(result.violations.iter().any(|v| v.message.contains("an alias the guard cannot resolve")), "{:?}", result.violations);
        }
    }

    #[test]
    fn configuration_destinations_require_a_literal_name() {
        for name in ["{A,B}", "A?", "A*", "A[0]", "$A", "`name`", "(A)", ""] {
            for program in ["export", "read", "getln", "printf", "for"] {
                assert!(
                    configuration_destination(program, name).is_some(),
                    "{program}: {name}"
                );
            }
        }
        assert!(configuration_destination("export", "FOO=$BAR").is_none());
        assert!(configuration_destination("export", "PATH+=:/x").is_none());
        assert!(configuration_destination("export", "{A,B}{C,D}{E,F}{G,H}").is_some());
        for command in [
            "cat <<'EOF'\n${HOME:=/evil}\nEOF\ngit zz",
            "cat <<EOF\n${HOME}\nEOF\ngit zz",
            "cd \"$HOME/src/x\" && git push origin task/x",
            "git commit -m 'set HOME'",
        ] {
            assert!(configuration_line_backstop(command).is_none(), "{command}");
        }
        // Parameter scanning must retain nested commands from data heredocs.
        let segments = expand_commands("cat <<EOF\n${FOO:-$(git push origin main)}\nEOF");
        assert!(
            segments.iter().any(|s| s.contains("git push origin main")),
            "{segments:?}"
        );
    }

    #[test]
    fn configuration_expansions_and_arrays_name_the_write() {
        for command in [
            "git -c x.y=$[HOME=1] zz",
            "git zz $[HOME=1]",
            "cat <<EOF\n$[HOME=1]\nEOF\ngit zz",
        ] {
            assert!(
                configuration_line_backstop(command).is_some_and(|reason| reason.contains("HOME")),
                "{command}"
            );
        }
        for command in ["declare -a arr=(1 2)", "arr=(1 2)"] {
            assert!(
                configuration_shell_change(command)
                    .is_some_and(|reason| reason.contains("arr") && !reason.contains("2)")),
                "{command}"
            );
        }
        for command in [
            "git log -1 \"$((1+1))\"",
            "git log -1 '$[HOME=1]'",
            "git log -1 \\$[HOME=1]",
        ] {
            assert!(configuration_line_backstop(command).is_none(), "{command}");
        }
    }

    #[test]
    fn configuration_closing_rule_reaches_transports_and_discards() {
        for command in [
            "export H{OME,X}=/evil; git fetch origin",
            "printf HOME; git pull origin task/x",
            "exec {HOME}>/dev/null; git reset --hard",
            "{HOME,X}=/evil git reset --hard",
            "env HOM?=/evil git push origin task/x",
            "command env H{OME,X}=/evil git push origin task/x",
        ] {
            let result = report(command, "task/work");
            assert!(
                blocks(&result.violations),
                "{command}: {:?}",
                result.violations
            );
        }
    }

    #[test]
    fn configuration_words_in_operands_are_not_environment_changes() {
        for command in [
            "git commit -m 'docs: explain gitconfig includes'",
            "git commit -m 'move to HOME page'",
            // A checkout path is a write target (TSK-1002 Fable review 15),
            // so this control names one outside the Git directory.
            "git checkout -- docs/gitconfig-notes.md",
            "git log -1 -- docs/gitconfig.md && git push origin feat/x",
        ] {
            let result = report(command, "task/work");
            assert!(
                !blocks(&result.violations),
                "{command}: {:?}",
                result.violations
            );
        }
    }

    #[test]
    fn configuration_environment_changes_refuse_branch_and_discard_decisions() {
        for command in [
            "declare -x GIT_CONFIG_GLOBAL=/tmp/config; git push origin task/work",
            "typeset -x GIT_CONFIG_GLOBAL=/tmp/config; git push origin task/work",
            "readonly GIT_CONFIG_GLOBAL=/tmp/config; git push origin task/work",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.bare GIT_CONFIG_VALUE_0=true git commit -m fix",
            "BARE=true git --config-env=core.bare=BARE commit -m fix",
            "GIT_CONFIG_GLOBAL=/tmp/config git branch -D feature",
            "env -u GIT_CONFIG_SYSTEM git reset --hard",
            "GIT_CONFIG_NOSYSTEM=1 git push origin task/work",
            "export HOME=/tmp/config; git push origin task/work",
            "env --unset=XDG_CONFIG_HOME git push origin task/work",
            "command env HOME=/tmp/config git commit -m fix",
        ] {
            let result = report(command, "task/work");
            assert!(blocks(&result.violations), "{command}: {:?}", result.violations);
            assert!(result.violations.iter().any(|v| v.message.contains("GIT_CONFIG") || v.message.contains("HOME") || v.message.contains("--config-env")), "{command}: {:?}", result.violations);
        }
    }

    #[test]
    fn alias_operands_are_not_configuration_changes() {
        for command in [
            "git st docs/gitconfig.md",
            "git st -- HOME",
            "git st git/config",
        ] {
            let result = report(command, "task/work");
            assert!(
                !blocks(&result.violations),
                "{command}: {:?}",
                result.violations
            );
        }
    }

    #[test]
    fn alias_reader_removes_only_its_output_terminator() {
        let temp = tempfile::tempdir().unwrap();
        git2::Repository::init(temp.path()).unwrap();
        let value = "!printf value\r\n";
        let config = vec![format!("alias.x={value}")];
        assert_eq!(
            read_alias(
                temp.path(),
                &AliasQuery {
                    target: None,
                    config: &config,
                    environment: &BTreeMap::new(),
                    name: "x"
                }
            ),
            AliasAnswer::Expansion(value.into())
        );
    }

    #[test]
    fn unicode_blanks_stay_in_shell_operands() {
        for blank in ['\u{a0}', '\u{2003}', '\u{202f}', '\r', '\u{b}', '\u{c}'] {
            let name = format!("release{blank}");
            assert_eq!(command_argv(&format!("git push origin {name}"))[3], name);
            let chars: Vec<_> = format!("{name} next").chars().collect();
            assert_eq!(redirect_word(&chars, 0).0, name);
            assert_eq!(
                line_words(&format!("echo {name}")).last(),
                Some(name.as_str())
            );
            let chars: Vec<_> = format!("<<{name}\n").chars().collect();
            assert_eq!(parse_heredoc_operator(&chars, 0).unwrap().0.delimiter, name);
            assert_eq!(
                expand_commands(&format!("echo {name}"))[0],
                format!("echo {name}")
            );
            assert!(paren_in_word(&format!("case{blank}")));
        }
        assert_eq!(
            qualifier_code("e\u{a0}git push origin main\u{a0}"),
            vec!["git push origin main"]
        );
        assert_eq!(qualifier_code("+\u{a0}"), vec!["\u{a0}"]);
        assert!(expand_commands("{\u{a0}echo ok")
            .iter()
            .any(|s| s.starts_with("{\u{a0}")));
        assert!(expand_commands("echo x\u{a0}} tail")
            .iter()
            .any(|s| s.contains("x\u{a0}}")));
        assert_eq!(
            match sed_script_writes(&["w file\u{a0}".into()], Path::new(".")) {
                SedRead::Read(paths) => paths,
                other @ SedRead::Unreadable { .. } => panic!("{other:?}"),
            },
            vec!["file\u{a0}"]
        );
        assert_eq!(
            split_alias("push origin release\u{a0}").unwrap()[2],
            "release\u{a0}"
        );
        assert_eq!(
            split_alias("push\torigin\nrelease").unwrap(),
            ["push", "origin", "release"]
        );
        assert_eq!(split_alias("version\u{c}").unwrap(), ["version\u{c}"]);
    }
    use super::super::policy::PolicyLevel;
    use super::*;

    /// Round seven on issue 79: a link whose name is not valid UTF-8 and that
    /// points at an enforcement file is followed on its exact path, not on a
    /// storage key that resolves to nothing.
    #[cfg(unix)]
    #[test]
    fn a_glob_reach_follows_a_link_whose_name_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git2::Repository::init(&root).unwrap();
        std::fs::create_dir_all(root.join(".codeflow")).unwrap();
        std::fs::write(root.join(".codeflow/policy.json"), "{}").unwrap();
        let odd = root.join(std::ffi::OsStr::from_bytes(b"alias-\xe9"));
        if std::os::unix::fs::symlink(".codeflow/policy.json", &odd).is_err() {
            return; // this volume refuses names that are not UTF-8
        }
        std::os::unix::fs::symlink(".codeflow/policy.json", root.join("alias-plain")).unwrap();
        assert!(
            glob_reach("alias-p*", &root, &root).is_some(),
            "the valid control"
        );
        std::fs::remove_file(root.join("alias-plain")).unwrap();
        assert!(glob_reach("alias-*", &root, &root).is_some());
    }

    /// Issue 79: `-name '??'` may match a name of two bytes that is not valid
    /// UTF-8 (one replacement character as text), so the candidate stays; a
    /// literal pattern is judged as before.
    #[cfg(unix)]
    #[test]
    fn a_find_name_filter_keeps_a_candidate_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt as _;
        let odd = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/repo/.git/\xe2\x82"));
        let wildcard = vec![("??".to_string(), false)];
        assert!(find_name_matches(Some(&wildcard), &odd));
        let literal = vec![("config".to_string(), false)];
        assert!(!find_name_matches(Some(&literal), &odd));
        let star = vec![("*".to_string(), false)];
        assert!(find_name_matches(Some(&star), &odd));
    }

    fn ctx<'a>(policy: &'a GitPolicy, branch: &'a str) -> GuardContext<'a> {
        GuardContext {
            policy,
            current_branch: branch,
            integrate_token: false,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        }
    }

    #[test]
    fn disabled_integrity_keeps_literal_runner_branch_checks() {
        let policy = GitPolicy {
            hook_integrity: PolicyLevel::Allow,
            ..GitPolicy::default()
        };
        let mut context = ctx(&policy, "task/example");
        context.discard_lookup = None;
        let findings = evaluate(
            "git rebase --unclassified -x 'git push origin HEAD:main' HEAD~1",
            &context,
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.rule == "git.push_to_protected"),
            "{findings:?}"
        );
    }

    /// TSK-1050: git-guard reads whether a line names `RIPGREP_CONFIG_PATH`
    /// once per line, not once per segment. The read expands the whole line,
    /// so a read per segment made a long chain quadratic. Verdicts stay the
    /// same, including a line that names the variable.
    #[test]
    fn a_long_chain_reads_the_ripgrep_config_name_once() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        let policy = GitPolicy::default();
        let context = ctx(&policy, "task/example");
        let judge = |command: &str| {
            super::RIPGREP_LINE_READS.with(|reads| reads.set(0));
            let rules: Vec<_> = super::evaluate_report_at(command, &context, &root)
                .violations
                .into_iter()
                .map(|violation| violation.rule)
                .collect();
            (super::RIPGREP_LINE_READS.with(std::cell::Cell::get), rules)
        };
        let one = "rg needle docs && cat notes.txt";
        let (single, single_rules) = judge(one);
        assert!(single >= 1, "the check reads the line: {single}");
        let long = vec![one; 40].join(" && ");
        let (reads, rules) = judge(&long);
        assert_eq!(reads, single, "reads grew with the segment count");
        assert_eq!(rules, single_rules);
        let named = format!("RIPGREP_CONFIG_PATH=rc {long}");
        let (reads, _) = judge(&named);
        assert_eq!(reads, single, "a line naming the variable");
    }

    /// The checks of one segment that read the whole line (`own_literal`,
    /// the write checks' line assignments and Git literals, the path-word
    /// readers) read it once per guard evaluation, so a chain of many
    /// segments costs what one does (TSK-1050 AC-8).
    #[test]
    fn a_long_chain_reads_its_whole_line_once_per_reader() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        let policy = GitPolicy::default();
        let context = ctx(&policy, "task/example");
        let judge = |command: &str| {
            super::SEGMENT_LINE_READS.with(|reads| reads.set(0));
            let mut rules: Vec<_> = super::evaluate_report_at(command, &context, &root)
                .violations
                .into_iter()
                .map(|violation| violation.rule)
                .collect();
            rules.sort();
            rules.dedup();
            (super::SEGMENT_LINE_READS.with(std::cell::Cell::get), rules)
        };
        let one = "rg needle docs && cat notes.txt && rm -f \"$D/x\" && git status";
        let (single, single_rules) = judge(one);
        // Each kept reading is made once per form of the line the checks
        // read (the line as written and the forms they derive from it).
        assert!(single >= 4, "each reader reads the line: {single}");
        let long = vec![one; 40].join(" && ");
        let (reads, rules) = judge(&long);
        assert_eq!(reads, single, "reads grew with the segment count");
        assert_eq!(rules, single_rules);
    }

    /// Every kept line reading equals the reading made with no cache, for a
    /// corpus of distinct lines read in one scope, and every verdict, the
    /// line naming `RIPGREP_CONFIG_PATH` included, is the same with and
    /// without the cache (Codex review 02 of PR 386).
    #[test]
    fn kept_line_readings_match_fresh_readings_and_verdicts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        let policy = GitPolicy::default();
        let context = ctx(&policy, "task/example");
        let one = "rg needle docs && cat notes.txt";
        let chain = vec![one; 40].join(" && ");
        let corpus = [
            one.to_string(),
            format!("RIPGREP_CONFIG_PATH=rc {chain}"),
            chain.clone(),
            "rg --pre ./x needle docs".into(),
            "x=.claude/settings.json; rm -f \"$x\" && git status".into(),
            "find . -name '*.md' -exec sed -i s/a/b/ {} +".into(),
            "printf x | xargs rm && printf y | xargs rm".into(),
            "sed -i 's/a/b/' .claude/settings.json".into(),
            "git -c core.hooksPath=/tmp/h commit -m x && cat a".into(),
            "rm -rf \"$D/x\" && echo ok".into(),
            "bash -c 'rg -n x docs; cat y'".into(),
        ];
        let readings = |line: &str| {
            format!(
                "{:?} {:?} {:?} {:?} {:?} {:?} {:?}",
                super::line_expansion(line),
                super::line_argvs(line),
                super::line_commands(line),
                super::line_assignments(line),
                super::line_path_words(line),
                super::line_path_readings(line),
                super::line_names_ripgrep_config(line),
            )
        };
        let set_off = |off: bool| super::LINE_READS_OFF.with(|flag| flag.set(off));
        set_off(true);
        let fresh: Vec<String> = corpus.iter().map(|line| readings(line)).collect();
        let fresh_verdicts: Vec<String> = corpus
            .iter()
            .map(|line| format!("{:?}", super::evaluate_report_at(line, &context, &root)))
            .collect();
        set_off(false);
        {
            let _scope = super::super::edit_guard::RepoFactsScope::enter();
            for _ in 0..2 {
                for (line, fresh) in corpus.iter().zip(&fresh) {
                    assert_eq!(&readings(line), fresh, "{line}");
                }
            }
        }
        for (line, fresh) in corpus.iter().zip(&fresh_verdicts) {
            let kept = format!("{:?}", super::evaluate_report_at(line, &context, &root));
            assert_eq!(&kept, fresh, "{line}");
        }
    }

    /// A guard context with an injected `gh pr merge` base-branch resolver.
    fn ctx_with_lookup<'a>(
        policy: &'a GitPolicy,
        branch: &'a str,
        lookup: &'a dyn Fn(&str) -> Option<String>,
    ) -> GuardContext<'a> {
        GuardContext {
            policy,
            current_branch: branch,
            integrate_token: false,
            pr_base_lookup: Some(lookup),
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        }
    }

    /// A guard context with an injected retarget-dir → branch resolver.
    fn ctx_with_dir_branch<'a>(
        policy: &'a GitPolicy,
        branch: &'a str,
        resolver: &'a dyn Fn(&Retarget<'_>) -> Option<TargetRepo>,
    ) -> GuardContext<'a> {
        GuardContext {
            policy,
            current_branch: branch,
            integrate_token: false,
            pr_base_lookup: None,
            dir_target_lookup: Some(resolver),
            alias_lookup: Some(&fixture_alias),
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        }
    }

    fn default_policy() -> GitPolicy {
        GitPolicy::default()
    }

    /// A resolver answer for a directory inside the session repository.
    #[allow(clippy::unnecessary_wraps)] // the resolver's return type
    fn same_repo(branch: &str) -> Option<TargetRepo> {
        Some(TargetRepo {
            branch: branch.to_string(),
            policy: None,
            root: None,
            case_insensitive: true,
        })
    }

    fn release_policy() -> GitPolicy {
        GitPolicy {
            protected_branches: vec!["main".into(), "master".into(), "release/*".into()],
            ..GitPolicy::default()
        }
    }

    // -- payload parsing --

    #[test]
    fn test_payload_parse_bash() {
        let json = r#"{"tool_name":"Bash","tool_input":{"command":"git status"},"cwd":"/x"}"#;
        let p = HookPayload::parse(json).unwrap();
        assert_eq!(p.shell_command(), Some("git status"));
        assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/x")));
    }

    #[test]
    fn test_payload_parses_codex_shaped_extra_fields() {
        // The Codex hooks engine sends the same field names PLUS extras
        // (turn_id, model, permission_mode "dontAsk") and a nullable
        // transcript_path. The lenient payload must ignore the extras and parse
        // — this is what lets one `codeflow hook <guard>` serve both harnesses.
        let json = r#"{
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "git status"},
            "session_id": "abc",
            "cwd": "/repo",
            "transcript_path": null,
            "turn_id": "t-1",
            "model": "gpt-5.5",
            "permission_mode": "dontAsk"
        }"#;
        let p = HookPayload::parse(json).unwrap();
        assert_eq!(p.shell_command(), Some("git status"));
        assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/repo")));
    }

    #[test]
    fn test_payload_parse_powershell() {
        let json =
            r#"{"tool_name":"PowerShell","tool_input":{"command":"git status"},"cwd":"C:\\repo"}"#;
        let p = HookPayload::parse(json).unwrap();
        assert_eq!(p.shell_command(), Some("git status"));
        assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new(r"C:\repo")));
    }

    #[test]
    fn test_payload_parse_grok_camelcase_shell() {
        let json = r#"{
            "hookEventName": "pre_tool_use",
            "toolName": "run_terminal_command",
            "toolInput": {"command": "git status"},
            "cwd": "/repo"
        }"#;
        let p = HookPayload::parse(json).unwrap();
        assert_eq!(p.shell_command(), Some("git status"));
        assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/repo")));
    }

    /// TSK-215: Grok Build 1.0.46 sends each field under both spellings
    /// (captured from a live session). Equal duplicates are one field; the
    /// guard reads the command instead of dropping the payload as unreadable
    /// and allowing it.
    #[test]
    fn test_payload_parse_grok_with_both_spellings() {
        let json = r#"{
            "hookEventName": "pre_tool_use",
            "cwd": "/repo",
            "toolName": "run_terminal_command",
            "toolInput": {"command": "git commit -m x", "description": "d"},
            "hook_event_name": "PreToolUse",
            "tool_name": "run_terminal_command",
            "tool_input": {"command": "git commit -m x", "description": "d"}
        }"#;
        let p = HookPayload::parse(json).unwrap();
        assert_eq!(p.shell_command(), Some("git commit -m x"));
        assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/repo")));
    }

    /// Spellings that disagree name two different calls; reading either one
    /// could judge a command other than the one the harness runs.
    #[test]
    fn test_payload_conflicting_spellings_are_malformed() {
        for json in [
            r#"{"toolName":"run_terminal_command","tool_name":"Write","tool_input":{"command":"git commit"}}"#,
            r#"{"tool_name":"Bash","toolInput":{"command":"git commit"},"tool_input":{"command":"git status"}}"#,
        ] {
            let err = HookPayload::parse(json).unwrap_err();
            assert!(err.to_string().contains("disagree"), "{json}: {err}");
        }
    }

    #[test]
    fn test_payload_non_bash_tool_ignored() {
        let json = r#"{"tool_name":"Write","tool_input":{"file_path":"a"}}"#;
        let p = HookPayload::parse(json).unwrap();
        assert_eq!(p.shell_command(), None);
    }

    #[test]
    fn test_payload_malformed_json_is_error() {
        assert!(HookPayload::parse("{ nope").is_err());
    }

    /// TSK-147 round 3 F5: input that is not a JSON object is a harness
    /// entry that does not pass the payload through, which a local edit
    /// clears. Round 4: so is a JSON object whose known field has the wrong
    /// type. The payload struct ignores unknown fields, so a wrong type on a
    /// field it reads is the only way an object fails, and nothing in it
    /// shows a newer harness schema rather than a mangled payload.
    #[test]
    fn a_payload_that_is_not_a_json_object_is_malformed() {
        for input in ["", "not json", "{ nope", "[]", "\"x\"", "42"] {
            assert!(
                matches!(HookPayload::parse(input), Err(PayloadError::Malformed(_))),
                "{input:?}"
            );
        }
    }

    #[test]
    fn a_known_field_with_the_wrong_type_is_malformed_and_named() {
        for (input, field) in [
            (r#"{"tool_name": 5}"#, "tool_name"),
            (r#"{"toolName": 5}"#, "tool_name"),
            (r#"{"tool_input": "git status"}"#, "tool_input"),
            (
                r#"{"tool_input": {"command": ["git"]}}"#,
                "tool_input.command",
            ),
            (r#"{"cwd": 7}"#, "cwd"),
        ] {
            let Err(PayloadError::Malformed(why)) = HookPayload::parse(input) else {
                panic!("{input:?} is not malformed");
            };
            assert!(why.contains(&format!("`{field}`")), "{input:?}: {why}");
        }
        // Fields this build does not read are ignored, not refused.
        assert!(HookPayload::parse(r#"{"tool_name":"Bash","extra":[1]}"#).is_ok());
    }

    // -- commit on protected --

    #[test]
    fn test_commit_on_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git commit -m 'feat: x'", &ctx(&p, "main"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.commit_to_protected");
        assert_eq!(v[0].level, PolicyLevel::Block);
        assert!(v[0].remedy.contains("codeflow integrate"));
    }

    #[test]
    fn test_commit_on_feature_allowed() {
        let p = default_policy();
        assert!(evaluate("git commit -m 'feat: x'", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_commit_with_integrate_token_allowed() {
        let p = default_policy();
        let c = GuardContext {
            policy: &p,
            current_branch: "main",
            integrate_token: true,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        };
        assert!(evaluate("git commit -m 'feat: x'", &c).is_empty());
    }

    #[test]
    fn test_merge_on_protected_blocked() {
        // Charter AC #5: raw `git merge` into main blocked — now on the
        // dedicated merge_to_protected key (ADR-0007).
        let p = default_policy();
        let v = evaluate("git merge feat/x", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.merge_to_protected");
    }

    #[test]
    fn test_merge_with_integrate_token_allowed() {
        let p = default_policy();
        let c = GuardContext {
            policy: &p,
            current_branch: "main",
            integrate_token: true,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        };
        assert!(evaluate("git merge feat/x", &c).is_empty());
    }

    #[test]
    fn test_cherry_pick_on_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git cherry-pick abc123", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.merge_to_protected");
    }

    #[test]
    fn test_merge_key_independent_of_commit_key() {
        // merge_to_protected=off must not be overridden by commit_to_protected.
        let p = GitPolicy {
            merge_to_protected: PolicyLevel::Off,
            ..default_policy()
        };
        assert!(evaluate("git merge feat/x", &ctx(&p, "main")).is_empty());
        // ...but a plain commit on protected is still blocked by its own key.
        let v = evaluate("git commit -m 'x'", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.commit_to_protected");
    }

    #[test]
    fn test_merge_on_feature_allowed() {
        let p = default_policy();
        assert!(evaluate("git merge main", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_checkout_dodge_detected() {
        let p = default_policy();
        let v = evaluate("git checkout main && git merge feat/x", &ctx(&p, "feat/x"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.merge_to_protected");
    }

    #[test]
    fn test_switch_back_to_feature_not_flagged() {
        let p = default_policy();
        let v = evaluate(
            "git switch feat/y && git commit -m 'fix: y'",
            &ctx(&p, "main"),
        );
        assert!(v.is_empty());
    }

    #[test]
    fn test_checkout_new_branch_from_main_allowed() {
        let p = default_policy();
        let v = evaluate(
            "git checkout -b feat/z && git commit -m 'feat: z'",
            &ctx(&p, "main"),
        );
        assert!(v.is_empty());
    }

    #[test]
    fn test_commit_warn_level_warns() {
        let p = GitPolicy {
            commit_to_protected: PolicyLevel::Warn,
            ..default_policy()
        };
        let v = evaluate("git commit -m 'feat: x'", &ctx(&p, "main"));
        assert_eq!(v[0].level, PolicyLevel::Warn);
    }

    #[test]
    fn test_commit_check_off_silent() {
        let p = GitPolicy {
            commit_to_protected: PolicyLevel::Off,
            ..default_policy()
        };
        assert!(evaluate("git commit -m 'feat: x'", &ctx(&p, "main")).is_empty());
    }

    // -- push / force-push / delete --

    /// Round sixteen on issue 79: a protected branch whose name ends in a
    /// no-break space is compared whole, so an unquoted push to it is blocked
    /// as the quoted one is, and an alias that runs it is judged the same.
    #[test]
    fn a_push_to_a_protected_name_with_a_no_break_space_is_blocked() {
        let p = GitPolicy {
            protected_branches: vec!["release\u{a0}".into()],
            ..GitPolicy::default()
        };
        for command in [
            "git push origin HEAD:release\u{a0}",
            "git push origin 'HEAD:release\u{a0}'",
        ] {
            let v = evaluate(command, &ctx(&p, "feat/x"));
            assert_eq!(
                v.first().map(|v| v.rule.as_str()),
                Some("git.push_to_protected"),
                "{command}"
            );
        }
        assert!(evaluate("git push origin release", &ctx(&p, "feat/x")).is_empty());
        let words = split_alias("push origin HEAD:release\u{a0}").unwrap();
        assert_eq!(words.last().map(String::as_str), Some("HEAD:release\u{a0}"));
    }

    #[test]
    fn test_push_to_protected_explicit_refspec_blocked() {
        let p = default_policy();
        let v = evaluate("git push origin main", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.push_to_protected");
        assert!(v[0].message.contains("'main'"));
    }

    #[test]
    fn test_push_head_to_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git push origin HEAD:main", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.push_to_protected");
    }

    #[test]
    fn test_bare_push_on_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git push", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.push_to_protected");
    }

    #[test]
    fn test_push_feature_branch_allowed() {
        let p = default_policy();
        assert!(evaluate("git push origin feat/x", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git push -u origin feat/x", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_force_push_feature_branch_allowed() {
        // AC #4 / D8: force-push to a feature branch is normal.
        let p = default_policy();
        assert!(evaluate("git push --force origin feat/x", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git push -f origin feat/x", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate(
            "git push --force-with-lease origin feat/x",
            &ctx(&p, "feat/x")
        )
        .is_empty());
    }

    #[test]
    fn test_force_push_protected_blocked() {
        let p = default_policy();
        for cmd in [
            "git push --force origin main",
            "git push -f origin main",
            "git push --force-with-lease origin main",
            "git push origin +feat/x:main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            // `main` is also a branch agents never push (TSK-1479 AC-15).
            assert_eq!(v.len(), 2, "{cmd}");
            assert_eq!(v[0].rule, "git.force_push_protected", "{cmd}");
            assert_eq!(v[1].rule, AGENT_PUSH_RULE, "{cmd}");
        }
    }

    #[test]
    fn global_options_with_a_value_word_are_skipped() {
        // Issue 120: every git global option that takes the next word as its
        // value is skipped before the subcommand is read, so the value is
        // never judged as the subcommand and a push behind one is still seen.
        let p = default_policy();
        for cmd in [
            "git --attr-source HEAD push --force origin main",
            "git --shallow-file x push --force origin main",
            "git --config-env color.ui=C push --force origin main",
            "git --namespace n --attr-source=HEAD push --force origin main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.force_push_protected"), "{cmd}: {v:?}");
        }
        for cmd in [
            "C=never git --config-env color.ui=C log -1",
            "git --attr-source HEAD log -1",
            "git --shallow-file x status",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_delete_protected_via_push_blocked() {
        let p = default_policy();
        for cmd in [
            "git push origin --delete main",
            "git push origin :main",
            "git push -d origin main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            // `main` is also a branch agents never push (TSK-1479 AC-15).
            assert_eq!(v.len(), 2, "{cmd}");
            assert_eq!(v[0].rule, "git.delete_protected", "{cmd}");
            assert_eq!(v[1].rule, AGENT_PUSH_RULE, "{cmd}");
        }
    }

    #[test]
    fn test_delete_feature_branch_allowed() {
        let p = default_policy();
        assert!(evaluate("git push origin --delete feat/x", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git branch -D feat/x", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_delete_protected_local_branch_blocked() {
        let p = default_policy();
        let v = evaluate("git branch -D main", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.delete_protected");
    }

    /// Git accepts the delete flag inside a short option cluster, so the guard
    /// reads the cluster's letters rather than the whole token.
    #[test]
    fn test_delete_protected_local_branch_blocked_in_a_short_cluster() {
        let p = default_policy();
        for cmd in [
            "git branch -Dq main",
            "git branch -qd main",
            "git branch -dq main",
            "git branch -Df main",
            "git branch --delete -q main",
            "git branch -q -d main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.delete_protected"), "{cmd}: {v:?}");
        }
    }

    /// Harmless `git branch` options aimed at a PROTECTED branch: if the
    /// cluster reader mistook an attached option value for flags, these would
    /// raise a delete violation. An unprotected target could not show that.
    #[test]
    fn test_harmless_branch_options_on_a_protected_branch_are_not_deletes() {
        let p = default_policy();
        for cmd in [
            "git branch -v main",
            "git branch -uorigin/dev main",
            "git branch -u origin/dev main",
            "git branch --set-upstream-to=origin/dev main",
            "git branch -m main main2",
            "git branch --contains main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.delete_protected"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_clustered_delete_of_an_unprotected_branch_is_allowed() {
        let p = default_policy();
        for cmd in [
            "git branch -Dq topic",
            "git branch -qd topic",
            "git branch -v",
        ] {
            assert!(evaluate(cmd, &ctx(&p, "feat/x")).is_empty(), "{cmd}");
        }
    }

    #[test]
    fn test_update_ref_clustered_delete_of_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git update-ref -dz refs/heads/main", &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.delete_protected"), "{v:?}");
    }

    #[test]
    fn test_no_verify_inside_a_short_cluster_blocked() {
        let p = default_policy();
        for cmd in [
            "git commit -an -m wip",
            "git commit -anm wip",
            "git commit -n -m wip",
            "git commit -n",
            "git commit --no-verify",
        ] {
            let v = evaluate(cmd, &ctx(&p, "main"));
            assert!(has_rule(&v, "git.no_verify_bypass"), "{cmd}: {v:?}");
        }
    }

    /// Commit options that merely carry a value, on a PROTECTED branch where
    /// the no-verify rule can fire. Each must still raise the protected-commit
    /// rule, so the command is reaching the guard, and must not raise the
    /// bypass rule from an `n` inside an option value.
    #[test]
    fn test_commit_option_values_are_not_read_as_no_verify() {
        let p = default_policy();
        for cmd in [
            "git commit -mone",
            "git commit -m one -a",
            "git commit -am wip",
            "git commit -C HEAD",
            "git commit -uno",
            "git commit -tplan.txt",
            "git commit --message -n",
            "git commit --untracked-files=no -m wip",
        ] {
            let v = evaluate(cmd, &ctx(&p, "main"));
            assert!(has_rule(&v, "git.commit_to_protected"), "{cmd}: {v:?}");
            assert!(!has_rule(&v, "git.no_verify_bypass"), "{cmd}: {v:?}");
        }
    }

    // -- hard reset / rebase --

    // These judge in an owned repository with an unborn branch, where only
    // HEAD resolves. A reset to a revision is also judged by the enforcement
    // content it writes (TSK-1390), and one the guard cannot read refuses.
    #[test]
    fn test_hard_reset_on_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git reset --hard HEAD", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.hard_reset_protected");
    }

    #[test]
    fn test_hard_reset_on_feature_allowed() {
        let p = default_policy();
        let v = evaluate("git reset --hard HEAD", &ctx(&p, "feat/x"));
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn test_soft_reset_on_protected_allowed() {
        let p = default_policy();
        assert!(evaluate("git reset --soft HEAD~1", &ctx(&p, "main")).is_empty());
    }

    #[test]
    fn test_rebase_on_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git rebase feat/x", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.hard_reset_protected");
    }

    // -- glob extension (AC #3) --

    #[test]
    fn test_release_glob_honored_by_guard() {
        let p = release_policy();
        let v = evaluate("git commit -m 'fix: x'", &ctx(&p, "release/2.0"));
        assert_eq!(v[0].rule, "git.commit_to_protected");
        let v = evaluate("git push origin release/2.0", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.push_to_protected");
        let v = evaluate("git push -f origin release/2.0", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.force_push_protected");
        assert!(evaluate("git commit -m 'fix: x'", &ctx(&p, "feat/x")).is_empty());
    }

    // -- gh pr create body scan (AC #13) --

    #[test]
    fn test_pr_body_attribution_blocked() {
        let p = default_policy();
        let cmd = "gh pr create --title 'feat: x' --body 'Done.\n\nGenerated with Claude Code'";
        let v = evaluate(cmd, &ctx(&p, "feat/x"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.ai_attribution");
    }

    #[test]
    fn test_pr_body_coauthored_blocked() {
        let p = default_policy();
        let cmd =
            r#"gh pr create -t "feat: x" -b "ok Co-Authored-By: Claude <noreply@anthropic.com>""#;
        let v = evaluate(cmd, &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.ai_attribution");
    }

    #[test]
    fn test_pr_body_emoji_blocked() {
        let p = default_policy();
        let cmd = "gh pr create --title 'feat: x' --body 'ship it \u{1F680}'";
        let v = evaluate(cmd, &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.commit_emoji");
    }

    #[test]
    fn test_pr_body_policy_character_reported() {
        let p = default_policy();
        let cmd = "gh pr create --title 'feat: x' --body 'Adds a hook \u{2014} and a test.'";
        let v = evaluate(cmd, &ctx(&p, "feat/x"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.policy_characters");
        // The shipped default warns; a project that sets block is refused.
        assert_eq!(v[0].level, PolicyLevel::Warn);
        assert!(
            v[0].message.contains("em dash (U+2014)"),
            "{}",
            v[0].message
        );
    }

    // Grok review of the warn default, D2: a project that sets block (as
    // this repository does) still refuses a dashed PR body.
    #[test]
    fn test_pr_body_policy_character_blocked_when_policy_blocks() {
        let p = GitPolicy {
            policy_characters: PolicyLevel::Block,
            ..default_policy()
        };
        for cmd in [
            "gh pr create --title 'feat: x' --body 'Adds a hook \u{2014} and a test.'",
            "gh pr edit 12 --body 'Pages 1\u{2013}3.'",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert_eq!(v.len(), 1, "{cmd}");
            assert_eq!(v[0].rule, "git.policy_characters");
            assert_eq!(v[0].level, PolicyLevel::Block, "{cmd}");
        }
    }

    // Codex EPC-017 review, finding 5: an edited body is scanned too.
    #[test]
    fn test_pr_edit_body_policy_character_reported() {
        let p = default_policy();
        let inline = "gh pr edit 12 --body 'Adds a hook \u{2014} and a test.'";
        let v = evaluate(inline, &ctx(&p, "feat/x"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.policy_characters");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("body.md");
        std::fs::write(&path, "Summary: pages 1\u{2013}3.").unwrap();
        let from_file = format!("gh pr edit -F '{}'", path.display());
        let v = evaluate(&from_file, &ctx(&p, "feat/x"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.policy_characters");
        let clean = "gh pr edit 12 --title 'feat: x' --body 'Summary: adds a test.'";
        assert!(evaluate(clean, &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_pr_body_clean_allowed() {
        let p = default_policy();
        let cmd = "gh pr create --title 'feat: x' --body 'Summary: adds the hook plane.'";
        assert!(evaluate(cmd, &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_pr_body_scan_respects_policy_off() {
        let p = GitPolicy {
            ai_attribution: PolicyLevel::Off,
            commit_emoji: PolicyLevel::Off,
            policy_characters: PolicyLevel::Off,
            ..default_policy()
        };
        let cmd = "gh pr create --body 'Generated with Bot \u{1F916} \u{2013}'";
        assert!(evaluate(cmd, &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_pr_body_file_attribution_blocked() {
        let p = default_policy();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("body.md");
        std::fs::write(&path, "Summary.\n\nGenerated with Claude Code").unwrap();
        let cmd = format!(
            "gh pr create --title 'feat: x' --body-file '{}'",
            path.display()
        );
        let v = evaluate(&cmd, &ctx(&p, "feat/x"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.ai_attribution");
    }

    #[test]
    fn test_pr_body_file_clean_allowed() {
        let p = default_policy();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("body.md");
        std::fs::write(&path, "Summary: adds the hook plane.").unwrap();
        let cmd = format!("gh pr create -t 'feat: x' -F '{}'", path.display());
        assert!(evaluate(&cmd, &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn r16_missing_sed_script_and_unreadable_pr_stdin_refuse() {
        let policy = default_policy();
        for command in [
            "sed -i -f /no/such/script.sed README.md",
            "gh pr create --body-file -",
        ] {
            assert!(
                blocks(&evaluate(command, &ctx(&policy, "feat/x"))),
                "{command}"
            );
        }
    }

    #[test]
    fn test_pr_body_file_missing_refuses() {
        // An unreadable publication body cannot be certified.
        let p = default_policy();
        let cmd = "gh pr create -t 'feat: x' --body-file '/no/such/body/file.md'";
        let violations = evaluate(cmd, &ctx(&p, "feat/x"));
        assert!(violations
            .iter()
            .any(|v| v.rule == "git.pr_body" && v.message.contains("cannot read")));
    }

    // -- gh pr merge (ADR-0007) --

    #[test]
    fn test_gh_pr_merge_blocks_on_protected_base() {
        let p = default_policy();
        let lookup = |_: &str| Some("main".to_string());
        let v = evaluate(
            "gh pr merge 42 --squash",
            &ctx_with_lookup(&p, "feat/x", &lookup),
        );
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.pr_merge_to_protected");
        assert!(v[0].remedy.contains("performed by a human"));
    }

    #[test]
    fn test_gh_pr_merge_allows_proven_unprotected_base() {
        let p = default_policy();
        let lookup = |_: &str| Some("develop".to_string());
        assert!(evaluate(
            "gh pr merge 42 --squash",
            &ctx_with_lookup(&p, "feat/x", &lookup)
        )
        .is_empty());
    }

    #[test]
    fn test_gh_pr_merge_doubt_blocks() {
        // No lookup available, or the lookup fails → any doubt blocks.
        let p = default_policy();
        let v = evaluate("gh pr merge 42 --squash", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.pr_merge_to_protected");

        let lookup = |_: &str| None;
        let v = evaluate(
            "gh pr merge --merge",
            &ctx_with_lookup(&p, "feat/x", &lookup),
        );
        assert_eq!(v[0].rule, "git.pr_merge_to_protected");
    }

    #[test]
    fn test_gh_pr_merge_off_allows() {
        let p = GitPolicy {
            pr_merge_to_protected: PolicyLevel::Off,
            ..default_policy()
        };
        // Even with a protected base and no lookup, an off policy is silent.
        assert!(evaluate("gh pr merge 42 --squash", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_gh_pr_merge_delete_branch_blocked_regardless_of_base() {
        let p = default_policy();
        // Even a provably-unprotected base cannot rescue --delete-branch.
        let lookup = |_: &str| Some("develop".to_string());
        let v = evaluate(
            "gh pr merge 42 --squash --delete-branch",
            &ctx_with_lookup(&p, "feat/x", &lookup),
        );
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "git.pr_merge_delete_branch");
        assert!(v[0]
            .remedy
            .contains("delete the branch from the repo root separately"));
    }

    #[test]
    fn test_gh_pr_merge_delete_branch_blocked_even_when_policy_off() {
        // The --delete-branch guard is structural, not policy-gated.
        let p = GitPolicy {
            pr_merge_to_protected: PolicyLevel::Off,
            ..default_policy()
        };
        let v = evaluate("gh pr merge --delete-branch", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.pr_merge_delete_branch");
        assert_eq!(v[0].level, PolicyLevel::Block);
    }

    /// `gh` parses with pflag: `-d` is the registered shorthand for
    /// `--delete-branch` and boolean shorthands cluster, so the guard reads the
    /// flag rather than the exact long spelling.
    #[test]
    fn test_gh_pr_merge_delete_branch_read_as_a_flag() {
        let p = default_policy();
        for cmd in [
            "gh pr merge 42 -d",
            "gh pr merge -d 42",
            "gh pr merge 42 --delete-branch",
            "gh pr merge 42 -ds",
            "gh pr merge 42 -sd",
            "gh pr merge 42 -dm",
            "gh pr merge 42 -rd",
            "gh pr merge 42 --delete-branch=true",
            "gh pr merge 42 --squash --delete-branch",
            "gh pr merge 42 --delete-branch=false -sd",
            "gh pr merge 42 --delete-branch=false -d",
            "gh pr merge 42 --delete-branch=false --delete-branch",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.pr_merge_delete_branch"), "{cmd}: {v:?}");
        }
    }

    /// pflag does not abbreviate, an explicit false is not a request, and a
    /// value carrying the letter is not the flag.
    #[test]
    fn test_gh_pr_merge_without_a_delete_request() {
        let p = default_policy();
        let lookup = |_: &str| Some("develop".to_string());
        for cmd in [
            "gh pr merge 42 --del",
            "gh pr merge 42 --delete-branch=false",
            "gh pr merge 42 -d --delete-branch=false",
            "gh pr merge 42 -sd --delete-branch=false",
            "gh pr merge 42 --squash",
            "gh pr merge 42 -s",
            "gh pr merge 42 -b done-deleting",
            "gh pr merge 42 --body done-deleting",
        ] {
            let v = evaluate(cmd, &ctx_with_lookup(&p, "feat/x", &lookup));
            assert!(!has_rule(&v, "git.pr_merge_delete_branch"), "{cmd}: {v:?}");
        }
    }

    // -- anti-laundering of override tokens (ADR-0007) --

    #[test]
    fn test_laundering_env_prefix_blocked() {
        let p = default_policy();
        for cmd in [
            "CODEFLOW_HUMAN_OVERRIDE=1 git merge feat/x",
            "CODEFLOW_INTEGRATE_TOKEN=abc git merge feat/x",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(
                v.iter().any(|x| x.rule == "git.override_token_laundering"),
                "{cmd}: {v:?}"
            );
            assert!(v.iter().all(|x| x.level == PolicyLevel::Block));
        }
    }

    #[test]
    fn test_laundering_export_blocked() {
        let p = default_policy();
        let v = evaluate("export CODEFLOW_HUMAN_OVERRIDE=1", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.override_token_laundering");
        // Bare `export VAR` (priming) is also caught.
        let v = evaluate("export CODEFLOW_INTEGRATE_TOKEN", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.override_token_laundering");
    }

    #[test]
    fn test_laundering_env_command_blocked() {
        let p = default_policy();
        let v = evaluate(
            "env CODEFLOW_HUMAN_OVERRIDE=1 git merge feat/x",
            &ctx(&p, "feat/x"),
        );
        assert_eq!(v[0].rule, "git.override_token_laundering");
    }

    #[test]
    fn test_laundering_does_not_flag_unrelated_env() {
        let p = default_policy();
        assert!(evaluate("FOO=1 git status", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("export EDITOR=vim", &ctx(&p, "feat/x")).is_empty());
    }

    // -- --no-verify bypass (ADR-0007) --

    #[test]
    fn test_no_verify_bypass_on_protected_blocked() {
        let p = default_policy();
        for (cmd, branch) in [
            ("git commit --no-verify -m 'x'", "main"),
            ("git commit -n -m 'x'", "main"),
            ("git merge --no-verify feat/x", "main"),
            ("git push --no-verify origin main", "feat/x"),
        ] {
            let v = evaluate(cmd, &ctx(&p, branch));
            assert!(
                v.iter().any(|x| x.rule == "git.no_verify_bypass"),
                "{cmd}: {v:?}"
            );
        }
    }

    #[test]
    fn test_no_verify_on_feature_allowed() {
        let p = default_policy();
        assert!(evaluate("git commit --no-verify -m 'x'", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git push --no-verify origin feat/x", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_push_dry_run_n_not_treated_as_no_verify() {
        // `git push -n` is --dry-run, not --no-verify: must not be flagged.
        let p = default_policy();
        assert!(evaluate("git push -n origin feat/x", &ctx(&p, "feat/x")).is_empty());
    }

    // -- safe commands --

    #[test]
    fn test_everyday_commands_untouched() {
        let p = default_policy();
        for cmd in [
            "git status",
            "git log --oneline -5",
            "git add -A",
            "git diff main...HEAD",
            "cargo test -p codeflow-core",
            "ls -la",
            "git fetch origin",
            "gh pr view 12",
        ] {
            assert!(evaluate(cmd, &ctx(&p, "main")).is_empty(), "{cmd}");
        }
    }

    #[test]
    fn test_env_prefix_does_not_hide_git() {
        let p = default_policy();
        let v = evaluate("FOO=1 git commit -m 'feat: x'", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.commit_to_protected");
    }

    #[test]
    fn test_git_with_global_flags() {
        let p = default_policy();
        let v = evaluate("git -C /repo commit -m 'feat: x'", &ctx(&p, "main"));
        assert_eq!(v[0].rule, "git.commit_to_protected");
    }

    // -- tokenizer --

    #[test]
    fn test_shell_tokens_quotes() {
        assert_eq!(
            shell_tokens(r#"git commit -m "feat: a b" -n"#),
            vec!["git", "commit", "-m", "feat: a b", "-n"]
        );
        assert_eq!(
            shell_tokens("echo 'single quoted arg'"),
            vec!["echo", "single quoted arg"]
        );
    }

    #[test]
    fn test_shell_tokens_escapes() {
        assert_eq!(shell_tokens(r"echo a\ b"), vec!["echo", "a b"]);
    }

    #[test]
    fn a_double_quoted_backslash_escapes_only_what_the_shell_escapes() {
        // TSK-197: a quoted Windows path keeps its separators, as bash
        // passes them; an unquoted one loses them, as bash removes them.
        assert_eq!(
            shell_tokens(r#"git -C "C:\Users\a b\repo" status"#),
            vec!["git", "-C", r"C:\Users\a b\repo", "status"]
        );
        assert_eq!(
            shell_tokens(r"git -C C:\Users\a"),
            vec!["git", "-C", "C:Usersa"]
        );
        assert_eq!(
            shell_tokens(r#"echo "a\$b \"q\" c\\d \`e""#),
            vec!["echo", r#"a$b "q" c\d `e"#]
        );
        assert_eq!(shell_tokens("echo \"a\\\nb\""), vec!["echo", "ab"]);
    }

    fn has_rule(v: &[Violation], rule: &str) -> bool {
        v.iter().any(|x| x.rule == rule)
    }

    // -- hook/policy integrity (HOOK-PLANE SELF-DISARM) --

    #[test]
    fn test_hook_path_manipulation_blocked() {
        let p = default_policy();
        for cmd in [
            "git config core.hooksPath /tmp/evil",
            "git config --global core.hooksPath /tmp/evil",
            "git config --unset core.hooksPath",
            "git -c core.hooksPath=/dev/null commit -m x",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_config_env_hooks_path_blocked() {
        // `--config-env` sets the same key as `-c`, only sourcing the value
        // from an env var — the sibling bypass must block identically, in both
        // the `=`-joined and the space-separated form (case-insensitive key).
        let p = default_policy();
        for cmd in [
            "HOOKS=/dev/null git --config-env=core.hooksPath=HOOKS commit -m x",
            "HOOKS=/dev/null git --config-env core.hookspath=HOOKS commit -m x",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        // A non-hooksPath --config-env is not an integrity concern.
        assert!(evaluate(
            "NAME=x git --config-env=user.name=NAME commit -m 'feat: x'",
            &ctx(&p, "feat/x")
        )
        .is_empty());
    }

    #[test]
    fn test_config_get_hooks_path_allowed() {
        // Reading the value is harmless, whatever the mode, scope, source file
        // or display flags, and whatever the output is redirected to.
        let p = default_policy();
        for cmd in [
            "git config core.hooksPath",
            "git config core.hookspath",
            "git config --get core.hooksPath",
            "git config --get-all core.hooksPath",
            "git config --get-regexp hookspath",
            "git config -l",
            "git config --list --show-origin",
            "git config --show-origin core.hooksPath",
            "git config --show-scope --get core.hooksPath",
            "git config --local core.hooksPath",
            "git config --global --get core.hooksPath",
            "git config --worktree core.hooksPath",
            "git config --file .git/config core.hooksPath",
            "git config -f .git/config --get core.hooksPath",
            "git config --type=path core.hooksPath",
            "git config --type path core.hooksPath",
            "git config --default .githooks --get core.hooksPath",
            "git config get core.hooksPath",
            "git config get --show-origin core.hooksPath",
            "git config list",
            "git config core.hooksPath 2>/dev/null",
            "git config core.hooksPath 2>&1",
            "git config core.hooksPath > /tmp/hooks-path",
            "git config core.hooksPath || echo unset",
            "git -C /repo config core.hooksPath",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn keys_not_known_safe_refuse_at_user_and_system_scope() {
        // Review round ten: a list of code-running keys missed keys git runs
        // (`difftool.<tool>.path`, `gpg.ssh.defaultKeyCommand` and others),
        // so a key not known to run nothing refuses at this scope.
        let p = default_policy();
        for cmd in [
            "git config --global difftool.vimdiff.path /tmp/p.sh",
            "git config --global gpg.ssh.defaultKeyCommand /tmp/p.sh",
            "git config --global core.alternateRefsCommand /tmp/p.sh",
            "git config --global mergetool.vimdiff.path /tmp/p.sh",
            "git config --global imap.tunnel /tmp/p.sh",
            "git config --global instaweb.httpd /tmp/p.sh",
            "git config --global browser.chrome.path /tmp/p.sh",
            "git config --global man.less.path /tmp/p.sh",
            "git config --global submodule.foo.update '!sh /tmp/p.sh'",
            "git config --global pager.log less",
            "git config --global safe.directory '*'",
            "git config --global --rename-section old.x alias",
            "git config --system some.new.key x",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            "git config --local difftool.vimdiff.path /tmp/p.sh",
            "git config --global user.name Ada",
            "git config --global submodule.foo.update checkout",
            "git config --global pager.log true",
            "git config --global pull.rebase true",
            "git config --global push.autoSetupRemote true",
            "git config --global core.autocrlf input",
            "git config --global color.ui auto",
            "git config --global commit.gpgsign true",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn numeric_values_git_runs_as_programs_refuse() {
        // Review round thirteen: git reads `08` as no number, so to
        // `core.fsmonitor` and `pager.<command>` it is the program `08`; so
        // are `+08`, `008` and `08k`. `0x10` and `00` are numbers to git.
        let p = default_policy();
        for cmd in [
            "git config --global core.fsmonitor 08",
            "git config --global core.fsmonitor +08",
            "git config --global core.fsmonitor 008",
            "git config --global core.fsmonitor 08k",
            "git config --global pager.log 08",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            "git config --global core.fsmonitor true",
            "git config --global core.fsmonitor 0x10",
            "git config --global core.fsmonitor 00",
            "git config --global pager.log 2",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    /// TSK-1002 review 03: one grammar reads env's words for every walker.
    /// Each spelling of a directory change yields its directory and the
    /// command's index; a word the grammar does not hold is an error.
    #[test]
    fn env_words_read_every_option_spelling() {
        let words = |line: &str| command_argv(line);
        for (line, dirs, command) in [
            ("env -C d cat x", vec!["d"], "cat"),
            ("env -Cd cat x", vec!["d"], "cat"),
            ("env -iC d cat x", vec!["d"], "cat"),
            ("env -0ivCd cat x", vec!["d"], "cat"),
            ("env --chdir=d -- cat x", vec!["d"], "cat"),
            ("env --chdir d cat x", vec!["d"], "cat"),
            ("env --ch=d cat x", vec!["d"], "cat"),
            // env keeps only the last directory option (review 02, B4).
            ("env -C a -C b cat x", vec!["b"], "cat"),
            ("env -Ca --chdir=b cat x", vec!["b"], "cat"),
            ("env --chdir a -iC b cat x", vec!["b"], "cat"),
            ("env -u X -i -- FOO=1 cat x", vec![], "cat"),
            ("env -uX - FOO=1 cat x", vec![], "cat"),
            ("env --unset X --ignore-environment cat x", vec![], "cat"),
        ] {
            let tokens = words(line);
            let read = env_words(&tokens, 1).unwrap_or_else(|why| panic!("{line}: {why}"));
            assert_eq!(read.dirs, dirs, "{line}");
            assert_eq!(tokens[read.end], command, "{line}");
            assert_eq!(read.split, None, "{line}");
        }
        for (line, split) in [("env -iS 'cat x'", 1), ("env --split-string='cat x'", 1)] {
            assert_eq!(
                env_words(&words(line), 1).unwrap().split,
                Some(split),
                "{line}"
            );
        }
        for line in [
            "env --frobnicate cat x",
            "env --i cat x",
            "env -Z cat x",
            "env -C",
        ] {
            assert!(env_words(&words(line), 1).is_err(), "{line}");
        }
        let tokens = words("env -iC .git tee config");
        assert_eq!(
            strip_launchers(&tokens).map(|(program, _)| program),
            Some("tee")
        );
        assert_eq!(launcher_effects(&tokens), (vec![".git"], None));
    }

    /// TSK-1456: a word in front of the program that may be read either way
    /// stays the program of its own segment, and each other reading is a
    /// segment of its own; an assignment adds none.
    #[test]
    fn leading_words_add_every_reading_as_a_command() {
        let read = |line: &str| -> Vec<Vec<String>> {
            expand_commands(line)
                .iter()
                .map(|segment| command_argv(segment))
                .collect()
        };
        let words = |line: &str| command_argv(line);
        for (line, readings) in [
            (
                "X+=1 git push --force origin main",
                vec!["git push --force origin main"],
            ),
            ("A=1 a[0]=1 claude -p x", vec!["A=1 claude -p x"]),
            ("env X[0]=1 git push", vec!["env git push"]),
            (
                "nohup X+=1 Y+=2 claude -p x",
                vec!["nohup Y+=2 claude -p x", "nohup claude -p x"],
            ),
            (
                "env {X=1,git} push --force origin main",
                vec![
                    "env push --force origin main",
                    "env X=1 git push --force origin main",
                ],
            ),
        ] {
            // Each reading comes before the command it reads.
            let segments = read(line);
            let at = segments.iter().position(|s| s == &words(line));
            for reading in readings {
                let found = segments.iter().position(|s| s == &words(reading));
                assert!(found < at && found.is_some(), "{line}: {segments:?}");
            }
        }
        for line in [
            "FOO=1 git status",
            "A=b=c git status",
            "/tmp/a=b/git push origin task/x",
            "'=git' x",
            "git commit -m a=b",
            "make CC=gcc",
        ] {
            assert_eq!(read(line), vec![words(line)], "{line}");
        }
    }

    /// Expansion limits never erase the command behind an unplaced word.
    #[test]
    fn leading_words_past_expansion_limits_keep_the_command_and_refuse() {
        let values = [
            format!("{{{}}}", "x".repeat(BRACE_WORD_BYTES + 1)),
            format!("{{{}}}", vec!["x"; BRACE_WORD_LIMIT + 1].join(",")),
            "{1..1}".repeat(BRACE_DEPTH_LIMIT + 1),
        ];
        for name in ["X+=", "a[0]="] {
            for value in &values {
                for program in ["git", "gh"] {
                    for command in [
                        "git push --force origin main",
                        "git commit -m x",
                        "git -c core.hooksPath=/tmp/x commit -m x",
                    ] {
                        let line = format!("{name}{value}/{program} {command}");
                        let segments = expand_commands(&line);
                        assert!(
                            segments
                                .iter()
                                .any(|s| command_argv(s) == command_argv(command)),
                            "the command behind the leading word was lost"
                        );
                        assert!(segments.iter().any(|s| s == PROGRAM_UNREAD));
                    }
                }
            }
        }
    }

    /// TSK-1456 AC-9: a program word the shell rewrites before it looks the
    /// program up adds each rewritten command; a file substitution in the
    /// program position adds the marker that refuses the line.
    #[test]
    fn program_word_rewrites_add_their_commands() {
        let read = |line: &str| -> Vec<Vec<String>> {
            expand_commands(line)
                .iter()
                .map(|segment| command_argv(segment))
                .collect()
        };
        let words = |line: &str| command_argv(line);
        for (line, reading) in [
            (
                "{git,push} --force origin main",
                "git push --force origin main",
            ),
            ("env {claude,-p} x", "env claude -p x"),
            ("=git push origin main", "git push origin main"),
            ("A=1 =git push origin main", "A=1 git push origin main"),
            ("python{3..3} x.py", "python3 x.py"),
            (
                "{=git,push} --force origin main",
                "git push --force origin main",
            ),
            ("{'gi't,push} --force", "git push --force"),
        ] {
            let segments = read(line);
            let at = segments.iter().position(|s| s == &words(line));
            let found = segments.iter().position(|s| s == &words(reading));
            assert!(found < at && found.is_some(), "{line}: {segments:?}");
        }
        for line in [
            "<(echo git) push origin main",
            ">(echo git) push origin main",
            "X=1 <(echo git) x",
            "=(echo git) push origin main",
        ] {
            assert!(
                expand_commands(line).iter().any(|s| s == PROGRAM_UNREAD),
                "{line}: {:?}",
                expand_commands(line)
            );
        }
        for line in [
            "cat <(echo a) <(echo b)",
            "diff < <(echo a) b",
            "tee >(cat) < x",
            "echo {a",
            "git status",
            "= x",
        ] {
            let segments = expand_commands(line);
            assert!(
                !segments.iter().any(|s| s == PROGRAM_UNREAD),
                "{line}: {segments:?}"
            );
        }
        assert_eq!(read("echo {a"), vec![words("echo {a")]);
        assert_eq!(read("git status"), vec![words("git status")]);
        // A brace, pattern, `=` or `$` a quote or escape made literal is
        // text, so the word is read as written and adds no command.
        for line in [
            "'{git,push}' --force origin main",
            "\"{git,push}\" --force origin main",
            "\\{git,push\\} --force origin main",
            "{git\\,push} --force origin main",
            "'gi*' status",
            "gi\\* status",
            "\"/usr/bin/gi?\" status",
            "'$G' push origin main",
            "'=git' push origin main",
            "\\=git push origin main",
        ] {
            assert_eq!(read(line), vec![words(line)], "{line}");
        }
    }

    /// TSK-1456: shell text built from words as written reads back as the
    /// same words, with the same quoting.
    #[test]
    fn words_as_written_read_back_unchanged() {
        for line in [
            "git push --force origin main",
            "'{git,push}' x {a,b} 'it''s' \"a b\"",
            "\"$G\" '$G' $G \\$G $\\G a\\ b",
            "$'a\\'b' $\"x\" \"\\\\\" \"\\\"\" '\\'",
            "=git '=git' gi* 'gi*' \"\" ''",
            "~/x '~'/x \"${G:-git}\" ${G:-git}",
        ] {
            let (_, marks) = command_argv_marked(line);
            let text = requote_words(&marks);
            assert_eq!(command_argv_marked(&text).1, marks, "{line}: {text}");
            assert_eq!(command_argv(&text), command_argv(line), "{line}: {text}");
        }
        // A written character among the stand-ins is never read as one.
        let stand_in = char::from_u32(LITERAL_MARK + u32::from('=')).unwrap();
        for line in [
            format!("X{stand_in}1 git status"),
            format!("'X{stand_in}1' git status"),
            "$'X\\U000F003D1' git status".to_string(),
        ] {
            let (_, marks) = command_argv_marked(&line);
            assert_eq!(unmarked(&marks[0]), "X\u{FFFD}1", "{line}");
            assert!(!expands_marked(&marks[0]), "{line}");
        }
    }

    /// TSK-1456 AC-9: a program word the guard cannot fill in adds the
    /// command under each guarded name and as a launcher of later words.
    #[test]
    fn unread_program_words_add_each_reading() {
        let read = |line: &str| -> Vec<Vec<String>> {
            expand_commands(line)
                .iter()
                .map(|segment| command_argv(segment))
                .collect()
        };
        let words = |line: &str| command_argv(line);
        for (line, present, absent) in [
            (
                "$G push origin main",
                vec![
                    "git push origin main",
                    "gh push origin main",
                    "claude push origin main",
                    "codex push origin main",
                    "grok push origin main",
                    "push origin main",
                    "origin main",
                    "main",
                ],
                vec!["sh push origin main", "eval push origin main"],
            ),
            (
                "gi* -C repo status",
                vec!["git -C repo status", "repo status", "status"],
                vec![],
            ),
            (
                "$N -n 5 git push",
                vec!["5 git push", "git push"],
                vec!["sh -n 5 git push"],
            ),
            (
                "$S -c 'git push'",
                vec!["sh -c 'git push'", "git push"],
                vec![],
            ),
            ("$E 'git push'", vec!["eval 'git push'", "git push"], vec![]),
            (
                "$A $B x",
                vec!["claude $B x", "$B x", "claude x", "x"],
                vec![],
            ),
            (
                "\"$EDITOR\" notes.md",
                vec!["claude notes.md", "notes.md"],
                vec!["git notes.md"],
            ),
        ] {
            let segments = read(line);
            for reading in present {
                assert!(
                    segments.contains(&words(reading)),
                    "{line}: {reading}: {segments:?}"
                );
            }
            for reading in absent {
                assert!(
                    !segments.contains(&words(reading)),
                    "{line}: {reading}: {segments:?}"
                );
            }
        }
        // The test command and an assignment keep their single reading.
        for line in ["[ -f x ]", "[[ -f x ]]", "a[0]=1", "$(echo git) status"] {
            assert!(
                !read(line).contains(&words("claude -f x ]")),
                "{line}: {:?}",
                read(line)
            );
        }
        assert_eq!(read("[ -f x ]"), vec![words("[ -f x ]")]);
        let long = format!("$X {}", vec!["a"; UNREAD_ARGS_LIMIT + 1].join(" "));
        assert!(expand_commands(&long).iter().any(|s| s == PROGRAM_UNREAD));
        // Each reading names the words it reads, outermost first.
        let expanded = expand_commands_read("$A $B x; git status");
        let at = |line: &str| {
            expanded
                .segments
                .iter()
                .position(|s| command_argv(s) == words(line))
                .unwrap()
        };
        assert_eq!(unread_words(&expanded.readings, at("claude $B x")), ["$A"]);
        assert_eq!(
            unread_words(&expanded.readings, at("claude x")),
            ["$A", "$B"]
        );
        assert!(unread_words(&expanded.readings, at("$A $B x")).is_empty());
        assert!(unread_words(&expanded.readings, at("git status")).is_empty());
    }

    /// TSK-1456: an unquoted `${…}` or `$[…]` expansion holding a blank is
    /// one word to the shell. When the split words would misplace the
    /// program, the command is also read with one unknown value in its
    /// place; arguments keep the split reading alone.
    #[test]
    fn expansions_the_shell_keeps_in_one_word_are_read_joined() {
        let unknown = substitution_placeholder(false);
        for (segment, joined) in [
            ("X=${v: 1} git status", "X=\u{0} git status"),
            ("X=$[ 1 + 1 ] git status", "X=\u{0} git status"),
            ("X=${a[ 1 ]} git status", "X=\u{0} git status"),
            ("X=${v:-{ a }} git status", "X=\u{0} git status"),
            ("env X=${v:- a} git status", "env X=\u{0} git status"),
            ("${v:- git} status", "\u{0} status"),
        ] {
            assert_eq!(
                joined_expansion_reading(segment),
                Some(joined.replace('\u{0}', &unknown.to_string())),
                "{segment}"
            );
        }
        for segment in [
            // No blank, a quoted blank or a quoted expansion.
            "X=${v:1} git status",
            "X=\"${v: 1}\" git status",
            "X='${v: 1}' git status",
            "X=\\${v: 1} git status",
            // An expansion with no close is left as written.
            "X=${v: 1 git status",
            // Only an argument holds one.
            "git log ${v:- a}",
            "echo $[ 1 + 1 ]",
        ] {
            assert_eq!(joined_expansion_reading(segment), None, "{segment}");
        }
        let expanded = expand_commands_read("X=${v: 1} git status");
        assert!(expanded
            .segments
            .iter()
            .any(|s| strip_launchers(&command_argv(s))
                .is_some_and(|(program, args)| program == "git" && args == ["status"])));
        assert!(expanded
            .readings
            .iter()
            .any(|reading| reading.unread.is_none()));
    }

    /// TSK-1002 review 02: env's split string is read by env's grammar into
    /// the words env runs, so its own `-C` is read again; a form the guard
    /// does not read exactly is an error.
    #[test]
    fn env_split_strings_read_by_env_grammar() {
        let words = |line: &str| command_argv(line);
        for (line, expected) in [
            ("env -S '-C d cat x'", vec!["env", "-C", "d", "cat", "x"]),
            (
                "env -S'-C d cat x' y",
                vec!["env", "-C", "d", "cat", "x", "y"],
            ),
            (
                "env -iS '-C d cat x'",
                vec!["env", "-i", "-C", "d", "cat", "x"],
            ),
            (
                "env --split-string='-C d cat x'",
                vec!["env", "-C", "d", "cat", "x"],
            ),
            (
                "env -S '-C\\_d cat \"a b\"'",
                vec!["env", "-C", "d", "cat", "a b"],
            ),
            (
                "FOO=1 env -S \"cat 'a b'\"",
                vec!["FOO=1", "env", "cat", "a b"],
            ),
        ] {
            let read = env_split_argv(&words(line))
                .unwrap_or_else(|| panic!("{line}: no split"))
                .unwrap_or_else(|why| panic!("{line}: {why}"));
            assert_eq!(read, expected, "{line}");
        }
        for line in [
            "env -S '-C ${D} cat x'",
            "env -S '-C d \\c cat x'",
            "env -S '#cat x'",
            "env -S 'cat \"x'",
            "env -S \"cat 'a\\b'\"",
            "env -S 'cat \\q'",
        ] {
            assert!(
                matches!(env_split_argv(&words(line)), Some(Err(_))),
                "{line}"
            );
        }
        assert_eq!(env_split_argv(&words("env -C d cat x")), None);
    }

    #[test]
    fn env_split_string_and_nested_bodies_are_judged() {
        // Review round fourteen: `env -S` packs the command it runs into one
        // string, and a shell body can sit inside another body or an `eval`.
        // Each is read as the commands it runs, never as a program name.
        let p = default_policy();
        for cmd in [
            "env -S \"git config --global alias.x '!id'\"",
            "/usr/bin/env -S \"git config --global alias.x '!id'\"",
            "env -S'git config --global alias.x !id'",
            "env --split-string='git config --global alias.x !id'",
            "env --split-string 'git config --global alias.x !id'",
            "env --split 'git config --global alias.x !id'",
            "env -iS 'git config --global alias.x !id'",
            "env -u X -S 'git config --global alias.x !id'",
            "env -S 'git config --global' alias.x '!id'",
            "nice env -S 'git config --global alias.x !id'",
            "env -S \"sh -c 'git config --global alias.x !id'\"",
            "env -S \"env -S 'git config --global alias.x !id'\"",
            "bash -c \"bash -c 'git config --global alias.x !id'\"",
            "eval \"bash -c 'git config --global alias.x !id'\"",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            "env -S 'echo hi'",
            "env -S 'git config --global user.name Test'",
            "bash -c \"bash -c 'git status'\"",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
        // The packed string is never returned as a program.
        let words: Vec<String> = ["env", "-S", "git status"].map(String::from).to_vec();
        assert!(strip_launchers(&words).is_none());
        assert_eq!(
            expand_commands("env -S 'git status'")[1..],
            ["\"env\" git status".to_string()]
        );
        // A body nested past the limit refuses instead of passing unread.
        let mut deep = "git status".to_string();
        for _ in 0..12 {
            deep = format!("eval {}", deep.replace('\\', "\\\\").replace(' ', "\\ "));
        }
        assert!(
            expand_commands(&deep).iter().any(|s| s == NESTING_UNREAD),
            "{deep}"
        );
    }

    #[test]
    fn leading_assignment_before_split_string_allows_allowed_command() {
        let p = default_policy();
        for (case, command) in [
            ("direct control", "git config --global user.name Probe"),
            (
                "no-assignment control",
                "env -S 'git config --global user.name Probe'",
            ),
            (
                "leading assignment",
                "FOO=1 env -S 'git config --global user.name Probe'",
            ),
            (
                "two leading assignments",
                "FOO=1 BAR=2 env -S 'git config --global user.name Probe'",
            ),
        ] {
            let violations = evaluate(command, &ctx(&p, "feat/x"));
            assert!(violations.is_empty(), "{case}: {violations:?}");
            eprintln!("{case}: allowed");
        }
    }

    #[test]
    fn leading_assignment_before_split_string_preserves_refusal_rule() {
        let p = default_policy();
        for (case, command) in [
            ("direct control", "git config --global alias.x !id"),
            (
                "no-assignment control",
                "env -S 'git config --global alias.x !id'",
            ),
            (
                "leading assignment",
                "FOO=1 env -S 'git config --global alias.x !id'",
            ),
            (
                "runner configuration assignment",
                "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/tmp/hooks env -S 'git config --global user.name Probe'",
            ),
        ] {
            let violations = evaluate(command, &ctx(&p, "feat/x"));
            assert!(
                violations.iter().any(|violation| {
                    violation.rule == "git.hook_integrity" && violation.level == PolicyLevel::Block
                }),
                "{case}: {violations:?}"
            );
            eprintln!("{case}: refused by git.hook_integrity");
        }
    }

    /// TSK-1536 on main: a leading assignment before `env -S` no longer
    /// changes the verdict, so each form gets the verdict the same form gets
    /// without the assignment. The forms are ones the EPC-022 line judges
    /// more strictly (an expanding string, a `!` in double quotes, a
    /// non-ASCII launcher word); this pins the interim verdict on main.
    #[test]
    fn leading_assignment_before_split_string_keeps_the_bare_verdict() {
        let p = default_policy();
        let verdict = |command: &str| {
            evaluate(command, &ctx(&p, "feat/x"))
                .into_iter()
                .map(|violation| (violation.rule, violation.level))
                .collect::<Vec<_>>()
        };
        for form in [
            "env -S 'echo $X'",
            "env -S 'echo \"a!b\"'",
            "env -S 'n\u{456}ce git config --global user.name Probe'",
            "env -S 'cat \"x'",
        ] {
            let bare = verdict(form);
            let assigned = verdict(&format!("FOO=1 {form}"));
            assert_eq!(assigned, bare, "{form}");
            eprintln!("{form}: {bare:?} with and without FOO=1");
        }
    }

    /// TSK-1536 on main: split strings refused on their own stay refused
    /// after a leading assignment. Each refusal has a removal control that
    /// differs only in the refused part and carries no `git.hook_integrity`
    /// refusal, so the refusal comes from that part and not from the
    /// assignment. Inside `sh -c` the assignment is a variable change in a
    /// nested command, which `git.policy_authority` refuses on its own.
    #[test]
    fn leading_assignment_before_split_string_refuses_split_string_controls() {
        let p = default_policy();
        let rules = |command: &str| {
            evaluate(command, &ctx(&p, "feat/x"))
                .into_iter()
                .map(|violation| violation.rule)
                .collect::<Vec<_>>()
        };
        let mut wrong = Vec::new();
        for (case, refused, removed, removed_rules) in [
            (
                "alias operand",
                "FOO=1 env -S 'git config --global alias.x !id'",
                "FOO=1 env -S 'git config --global user.name Probe'",
                &[][..],
            ),
            (
                "alias operand inside sh -c",
                "sh -c \"FOO=1 env -S 'git config --global alias.x !id'\"",
                "sh -c \"FOO=1 env -S 'git config --global user.name Probe'\"",
                &["git.policy_authority"][..],
            ),
        ] {
            let got = rules(refused);
            if got.iter().any(|rule| rule == "git.hook_integrity") {
                eprintln!("{case}: refused by git.hook_integrity");
            } else {
                wrong.push(format!(
                    "{case}: not refused by git.hook_integrity: {got:?}"
                ));
            }
            let got = rules(removed);
            if got == removed_rules {
                eprintln!("{case} removal control: {got:?}");
            } else {
                wrong.push(format!(
                    "{case} removal control: {got:?}, expected {removed_rules:?}"
                ));
            }
        }
        // The hooksPath assignment refusal is the "runner configuration
        // assignment" row of `leading_assignment_before_split_string_preserves_refusal_rule`;
        // its removal control sets a harmless key with the same assignments.
        let removed = "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=Probe env -S 'git config --global user.name Probe'";
        let got = rules(removed);
        if got.is_empty() {
            eprintln!("hooksPath assignment removal control: {got:?}");
        } else {
            wrong.push(format!("hooksPath assignment removal control: {got:?}"));
        }
        // An unclosed quote in the split string is an error for env's
        // grammar after a leading assignment too, so the exec guard takes
        // its refusing path; the closed quote is its removal control.
        let words = |line: &str| command_argv(line);
        if matches!(
            env_split_argv(&words("FOO=1 env -S 'cat \"x'")),
            Some(Err(_))
        ) {
            eprintln!("unclosed quote: unread by env's grammar");
        } else {
            wrong.push("unclosed quote: read by env's grammar".to_string());
        }
        match env_split_argv(&words("FOO=1 env -S 'cat \"x\"'")) {
            Some(Ok(read)) if read == ["FOO=1", "env", "cat", "x"] => {
                eprintln!("unclosed quote removal control: read as {read:?}");
            }
            other => wrong.push(format!("unclosed quote removal control: {other:?}")),
        }
        assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
    }

    #[test]
    fn launcher_table_forms_carry_their_command_string() {
        // Review round fourteen sweep: every launcher in the walker's table
        // that can carry a command string, in front of a shell `-c`, an
        // `eval` or an `env -S`, has that string judged.
        let p = default_policy();
        let key = "git config --global alias.x !id";
        for launcher in [
            "command",
            "builtin",
            "exec",
            "nohup",
            "time",
            "nice -n 5",
            "timeout 5",
            "stdbuf -o0",
            "ionice -c 3",
            "caffeinate",
            "xcrun",
            "env",
            "env -C /tmp",
            "FOO=1",
        ] {
            for carrier in [
                format!("sh -c '{key}'"),
                format!("bash -lc '{key}'"),
                format!("eval '{key}'"),
                format!("env -S '{key}'"),
                format!("env -S \"sh -c '{key}'\""),
            ] {
                let cmd = format!("{launcher} {carrier}");
                let v = evaluate(&cmd, &ctx(&p, "feat/x"));
                assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
            }
        }
    }

    #[test]
    fn launchers_that_run_a_command_carry_it_to_the_git_checks() {
        // Review round fourteen, residual launchers: the string `flock -c`,
        // `script -c` and `watch` hand to a shell, the commands `parallel`
        // builds, the command words after `flock FILE`, `script FILE`,
        // `setsid` and `unbuffer`, and git or a command string under
        // `xargs` and `find -exec`.
        let p = default_policy();
        let refused = [
            "flock /tmp/l -c 'git config --global alias.x !id'",
            "flock -w 5 /tmp/l --command 'git config --global alias.x !id'",
            "flock /tmp/l git config --global alias.x '!id'",
            "script -c 'git config --global alias.x !id' /dev/null",
            "script -qc 'git config --global alias.x !id' /dev/null",
            "script --command='git config --global alias.x !id' /dev/null",
            "script -q /dev/null git config --global alias.x '!id'",
            "script -q /dev/null sh -c 'git config --global alias.x !id'",
            "watch 'git config --global alias.x !id'",
            "watch -n 1 git config --global alias.x '!id'",
            "parallel ::: 'git config --global alias.x !id'",
            "parallel git config --global alias.x ::: '!id'",
            "parallel 'git config --global {} !id' ::: alias.x",
            "parallel -j 2 sh -c ::: 'git config --global alias.x !id'",
            "parallel git config --global alias.x -- '!id'",
            "setsid sh -c 'git config --global alias.x !id'",
            "setsid -f git config --global alias.x '!id'",
            "unbuffer sh -c 'git config --global alias.x !id'",
            "unbuffer -p git config --global alias.x '!id'",
            "xargs sh -c 'git config --global alias.x !id'",
            "xargs -I{} git config --global alias.x '!id'",
            "xargs -I{} git config --global user.name Test",
            "find . -exec sh -c 'git config --global alias.x !id' \\;",
            "find . -execdir git config --global alias.x '!id' \\;",
            "find . -name x -ok git config --global alias.x '!id' {} +",
        ];
        for cmd in refused {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            "flock /tmp/l -c 'git status'",
            "script -q /dev/null git status",
            "script -q /dev/null git -c color.ui=never log",
            "watch git status",
            "parallel echo ::: a b",
            "setsid git config --global user.name Test",
            "find . -name '*.rs' -exec ls {} \\;",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
        // `xargs` and `find -exec` hand over only git or a command string:
        // another program's arguments come from input the guard cannot see.
        assert_eq!(expand_commands("printf x | xargs rm").len(), 2);
        assert_eq!(expand_commands("find . -exec rm {} +").len(), 1);
    }

    #[test]
    fn code_running_keys_refuse_at_user_and_system_scope() {
        // TSK-242: a key whose value git runs later, set where every
        // repository reads it, makes a later git command run a program no
        // guard sees. Repository scope and reads stay allowed.
        let p = default_policy();
        for cmd in [
            "git config --global alias.co '!sudo id'",
            "git config --global Alias.co checkout",
            "git config --system core.pager 'less; id'",
            "git config --global core.editor vim",
            "git config --global core.sshCommand 'ssh -i k'",
            "git config --global core.fsmonitor ./hook",
            "git config --global credential.helper store",
            "git config --global credential.https://example.invalid.helper store",
            "git config --global diff.external ./d",
            "git config --global diff.tool.command ./d",
            "git config --global filter.x.clean ./c",
            "git config --global filter.x.smudge ./s",
            "git config --global include.path ~/evil.inc",
            "git config --global includeIf.gitdir:~/w/.path ~/evil.inc",
            "git config --global init.templateDir ~/t",
            "git config --global sequence.editor ./e",
            "git config --global gpg.program ./g",
            "git config --global --add alias.st status",
            "git config set --global alias.co checkout",
            "git config --file ~/.gitconfig alias.co checkout",
            "git config -f ~/.config/git/config core.pager cat",
            "git config --global --edit",
            // Review round one: a rename into a code-running section, and
            // the system file by name.
            "git config --global --rename-section harmless alias",
            "git config rename-section --global harmless.x credential.x",
            "git config --file /etc/gitconfig core.pager cat",
            "git config --file .gitconfig alias.x y",
            "git config --file ../.gitconfig alias.x y",
            "git config --file $HOME/.gitconfig alias.x y",
            // Review round eleven: a file that is not a repository's own
            // configuration may be one git reads for every repository, so a
            // project fixture refuses with it.
            "git config --file fixture.gitconfig alias.x y",
            "git config --file fixtures/.gitconfig alias.x y",
            "git config --file fixtures/git/config alias.x y",
            "git config --file fixtures/gitconfig alias.x y",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            "git config --global user.name x",
            "git config --global user.email x@example.invalid",
            "git config --global init.defaultBranch main",
            "git config --global --get alias.co",
            "git config --global --list",
            "git config --global --unset alias.co",
            "git config alias.co checkout",
            "git config --local core.pager cat",
            "git config --file .git/config alias.co checkout",
            "git config get --global core.editor",
            "git config --file fixtures/.gitconfig user.name x",
            "git config --global --rename-section old.x user.x",
            "git config --global --remove-section alias",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        // Review round three: a relative `--file` is read from the directory
        // git runs in. Nothing is written; only the verdict is read. The
        // home is the one the guard reads: `HOME`, else `USERPROFILE`.
        let home = crate::portable_path::user_home().unwrap();
        let user_dir = home.join(".config/git");
        let elsewhere = tempfile::tempdir().unwrap();
        let at =
            |cmd: &str, cwd: &Path| evaluate_report_at(cmd, &ctx(&p, "feat/x"), cwd).violations;
        for (cmd, cwd) in [
            (
                "git config --file config alias.x y".to_string(),
                user_dir.as_path(),
            ),
            (
                "git config --file .config/git/config alias.x y".to_string(),
                home.as_path(),
            ),
            (
                format!(
                    "git -C {} config --file config alias.x y",
                    crate::portable_path::slashed(&user_dir)
                ),
                elsewhere.path(),
            ),
            (
                "git -C \"$D\" config --file config alias.x y".to_string(),
                elsewhere.path(),
            ),
        ] {
            let v = at(&cmd, cwd);
            assert!(
                has_rule(&v, "git.hook_integrity"),
                "{cmd} in {cwd:?}: {v:?}"
            );
        }
        // Review round eleven: outside a repository's own configuration,
        // only a key known to run nothing passes.
        for cmd in [
            "git config --file config alias.x y",
            "git config --file fixtures/.gitconfig alias.x y",
        ] {
            let v = at(cmd, elsewhere.path());
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        let v = at("git config --file config user.name x", elsewhere.path());
        assert!(!has_rule(&v, "git.hook_integrity"), "{v:?}");
    }

    #[cfg(unix)]
    #[test]
    fn config_files_outside_a_repository_refuse_keys_not_known_safe() {
        // Review round eleven: git reads its system file under the prefix it
        // was built with (`/opt/homebrew/etc/gitconfig`), and the files a
        // configuration includes, so only a repository's own configuration
        // takes a key not known to run nothing. Nothing is written; only the
        // verdict is read.
        let p = default_policy();
        let temp = tempfile::tempdir().unwrap();
        let git_dir = |dir: &Path| {
            std::fs::create_dir_all(dir.join("objects")).unwrap();
            std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        };
        let repo = temp.path().join("repo");
        git_dir(&repo.join(".git"));
        let bare = temp.path().join("bare.git");
        git_dir(&bare);
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let system = elsewhere.join("gitconfig");
        std::fs::write(&system, "").unwrap();
        // A repository whose configuration is a link to another file.
        let linked = temp.path().join("linked");
        git_dir(&linked.join(".git"));
        std::os::unix::fs::symlink(&system, linked.join(".git").join("config")).unwrap();
        let at =
            |cmd: &str, cwd: &Path| evaluate_report_at(cmd, &ctx(&p, "feat/x"), cwd).violations;
        let repo_config = [".git", "config"].join("/");
        for cmd in [
            "git config --file /opt/homebrew/etc/gitconfig alias.x '!id'".to_string(),
            "git config --file=/opt/homebrew/etc/gitconfig alias.x '!id'".to_string(),
            "git config -f /opt/homebrew/etc/gitconfig alias.x '!id'".to_string(),
            "git config -f/opt/homebrew/etc/gitconfig alias.x '!id'".to_string(),
            "git config --file /usr/local/etc/gitconfig core.pager cat".to_string(),
            "git config --file /opt/local/etc/gitconfig core.editor vim".to_string(),
            "git config --file /Library/Developer/CommandLineTools/usr/share/git-core/gitconfig alias.x y".to_string(),
            "git config --file 'C:/Program Files/Git/etc/gitconfig' alias.x y".to_string(),
            "git config --file ~/etc/gitconfig alias.x '!id'".to_string(),
            "git config --file ~/.gitconfig.local alias.x '!id'".to_string(),
            "git config --file /tmp/scratch.cfg alias.x '!id'".to_string(),
            "git config --file /tmp/scratch.cfg mystery.key 1".to_string(),
            "git config --file /tmp/scratch.cfg --edit".to_string(),
            "git config --blob HEAD:x alias.x y".to_string(),
            format!("git config --file {} alias.x '!id'", system.display()),
            format!(
                "git -C {} config --file {repo_config} alias.x '!id'",
                linked.display()
            ),
            "GIT_CONFIG=/opt/homebrew/etc/gitconfig git config alias.x '!id'".to_string(),
            "env GIT_CONFIG=/opt/homebrew/etc/gitconfig git config alias.x '!id'".to_string(),
            "export GIT_CONFIG=/opt/homebrew/etc/gitconfig; git config alias.x '!id'"
                .to_string(),
            "GIT_CONFIG=\"$X\" git config set alias.x '!id'".to_string(),
        ] {
            let v = at(&cmd, &repo);
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            format!("git config --file {repo_config} alias.co checkout"),
            format!("git config -f ./{repo_config} core.pager cat"),
            "git config --file .git/config.worktree alias.co checkout".to_string(),
            "git config --file .git/worktrees/w/config.worktree alias.co checkout".to_string(),
            "git config --file .git/modules/sub/config alias.co checkout".to_string(),
            "git config -f .gitmodules submodule.a.branch main".to_string(),
            "git config -f .lfsconfig lfs.url https://example.invalid/lfs".to_string(),
            "git config --file /tmp/scratch.cfg user.name Ada".to_string(),
            "git config --file /opt/homebrew/etc/gitconfig --get alias.x".to_string(),
            "git config --file /opt/homebrew/etc/gitconfig --unset alias.x".to_string(),
            format!(
                "git config --file {}/config alias.co checkout",
                bare.display()
            ),
            format!(
                "git config --file {}/{repo_config} alias.co checkout",
                repo.display()
            ),
            "GIT_CONFIG=/opt/homebrew/etc/gitconfig git config --local alias.co checkout"
                .to_string(),
            format!("GIT_CONFIG={repo_config} git config alias.co checkout"),
            "GIT_CONFIG_GLOBAL=/dev/null git config alias.co checkout".to_string(),
        ] {
            let v = at(&cmd, &repo);
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        // The refusal names the file and what the value does.
        let v = at(
            "git config --file /opt/homebrew/etc/gitconfig core.pager 'sh x'",
            &repo,
        );
        let text = &v
            .iter()
            .find(|v| v.rule == "git.hook_integrity")
            .unwrap()
            .message;
        assert!(
            text.contains("`/opt/homebrew/etc/gitconfig`")
                && text.contains("runs that value as a program"),
            "{text}"
        );
    }

    #[cfg(unix)]
    #[test]
    #[allow(clippy::too_many_lines)] // One fixture tree serves every shape the round found.
    fn repository_scope_writes_are_judged_by_the_file_git_opens() {
        // Review round twelve: a default, `--local` or `--worktree` write
        // opens the selected git directory's configuration, and git follows
        // a symbolic link there. The links point at a file in the temporary
        // directory; nothing is written, only the verdict is read.
        let p = default_policy();
        let temp = tempfile::tempdir().unwrap();
        let temp_path = std::fs::canonicalize(temp.path()).unwrap();
        let system = temp_path.join("etc-elsewhere").join("gitconfig");
        std::fs::create_dir_all(system.parent().unwrap()).unwrap();
        std::fs::write(&system, "").unwrap();
        let git_dir = |dir: &Path, link: bool| {
            std::fs::create_dir_all(dir.join("objects")).unwrap();
            std::fs::create_dir_all(dir.join("refs").join("heads")).unwrap();
            std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            if link {
                std::os::unix::fs::symlink(&system, dir.join("config")).unwrap();
            } else {
                std::fs::write(dir.join("config"), "[core]\n").unwrap();
            }
        };
        let repo = temp_path.join("repo");
        git_dir(&repo.join(".git"), false);
        let modules = repo.join(".git").join("modules");
        git_dir(&modules.join("sub2"), true);
        std::fs::create_dir_all(modules.join("sub3").join("objects")).unwrap();
        let other = temp_path.join("other");
        git_dir(&other.join(".git"), false);
        std::os::unix::fs::symlink(&system, other.join(".git").join("config.worktree")).unwrap();
        let bare = temp_path.join("gd");
        git_dir(&bare, true);
        let bare2 = temp_path.join("gd2");
        std::fs::create_dir_all(bare2.join("objects")).unwrap();
        std::fs::write(bare2.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let linked = temp_path.join("linked");
        git_dir(&linked.join(".git"), true);
        // A linked worktree, whose `.git` is a file naming its git directory.
        let worktree = temp_path.join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", repo.join(".git").display()),
        )
        .unwrap();
        let broken = temp_path.join("broken");
        git_dir(&broken.join(".git"), false);
        std::fs::remove_file(broken.join(".git").join("config")).unwrap();
        std::os::unix::fs::symlink(temp_path.join("absent"), broken.join(".git").join("config"))
            .unwrap();
        let at =
            |cmd: &str, cwd: &Path| evaluate_report_at(cmd, &ctx(&p, "feat/x"), cwd).violations;
        let (s, t) = (system.display(), temp_path.display());
        for (cmd, cwd) in [
            (format!("ln -s {s} .git/modules/sub3/config"), &repo),
            (format!("ln -s {t}/config .git/modules/sub3/"), &repo),
            (format!("ln -sf -t .git/modules/sub3 {t}/config"), &repo),
            (format!("mv {t}/l .git/modules/sub3/config"), &repo),
            (
                "git --git-dir=.git/modules/sub2 config core.fsmonitor ./m".to_string(),
                &repo,
            ),
            (
                "GIT_DIR=.git/modules/sub2 git config core.sshCommand ./m".to_string(),
                &repo,
            ),
            (format!("ln -s {s} {t}/other/.git/config.worktree"), &repo),
            (
                format!("git -C {t}/other config --worktree core.fsmonitor ./m"),
                &repo,
            ),
            (format!("ln -s {s} {t}/gd2/config"), &repo),
            (
                format!("GIT_DIR={t}/gd git config core.fsmonitor ./m"),
                &repo,
            ),
            (format!("git --git-dir={t}/gd config core.pager ./m"), &repo),
            (format!("GIT_DIR={t}/gd3 git config core.pager ./m"), &repo),
            ("git config core.sshCommand ./m".to_string(), &linked),
            ("git config --local alias.x '!id'".to_string(), &linked),
            ("git config set credential.helper ./m".to_string(), &linked),
            ("git config --edit".to_string(), &linked),
            (
                format!("git -C {t}/linked config core.fsmonitor ./m"),
                &repo,
            ),
            ("git config core.pager ./m".to_string(), &broken),
            (
                "cd \"$D\" && git config core.sshCommand ./m".to_string(),
                &repo,
            ),
        ] {
            let v = at(&cmd, cwd);
            assert!(
                has_rule(&v, "git.hook_integrity"),
                "{cmd} in {cwd:?}: {v:?}"
            );
        }
        for (cmd, cwd) in [
            (
                "git config --file .git/config alias.co checkout".to_string(),
                &repo,
            ),
            (
                format!("git --git-dir={t}/repo/.git config alias.co checkout"),
                &repo,
            ),
            ("git config core.pager cat".to_string(), &repo),
            (
                "git config --file .git/config alias.co checkout".to_string(),
                &worktree,
            ),
            ("git config --worktree alias.co checkout".to_string(), &repo),
            ("git config user.name Ada".to_string(), &linked),
            ("git config core.fsmonitor true".to_string(), &linked),
            ("git config --unset core.sshCommand".to_string(), &linked),
            ("git config core.sshCommand".to_string(), &linked),
            ("ln -s README.md docs-link".to_string(), &repo),
            (format!("cp .git/modules/sub2/config {t}/backup"), &repo),
            ("cd \"$D\" && git config user.name Ada".to_string(), &repo),
        ] {
            let v = at(&cmd, cwd);
            assert!(
                !has_rule(&v, "git.hook_integrity"),
                "{cmd} in {cwd:?}: {v:?}"
            );
        }
        // The refusal names the link and where it leads.
        let v = at("git config core.sshCommand ./m", &linked);
        let text = &v
            .iter()
            .find(|v| v.rule == "git.hook_integrity")
            .unwrap()
            .message;
        assert!(
            text.contains("symbolic link to")
                && text.contains(&system.display().to_string())
                && text.contains("Replace the link"),
            "{text}"
        );
    }

    /// Issue 79 on the TSK-242 paths: an inherited location variable that is
    /// not text leaves the location unresolved, never unset.
    #[cfg(unix)]
    #[test]
    fn an_inherited_location_that_is_not_text_is_unresolved() {
        use std::os::unix::ffi::OsStringExt;
        let found = inherited_locations(|name| match name {
            "GIT_DIR" => Err(std::env::VarError::NotUnicode(
                std::ffi::OsString::from_vec(b"/tmp/\xff/.git".to_vec()),
            )),
            _ => Err(std::env::VarError::NotPresent),
        });
        assert!(found.unwrap_err().contains("`GIT_DIR`"));
        let found = inherited_locations(|name| match name {
            "GIT_DIR" => Ok("/tmp/repo/.git".to_string()),
            "GIT_WORK_TREE" => Ok(String::new()),
            _ => Err(std::env::VarError::NotPresent),
        });
        assert_eq!(found.unwrap(), [("GIT_DIR", "/tmp/repo/.git".to_string())]);
    }

    /// Issue 79 on the TSK-242 paths: a directory that is not text was read
    /// through its lossy spelling, which names no file, so its `.git/config`
    /// read as the repository's own by name alone and its links were never
    /// followed. It is not shown to be the repository's own file.
    #[cfg(unix)]
    #[test]
    fn a_config_below_a_directory_that_is_not_text_is_not_the_repositorys() {
        use std::os::unix::ffi::OsStringExt;
        let dir = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/caf\xff".to_vec()));
        assert_eq!(
            config_file_scope(".git/config", Some(std::slice::from_ref(&dir))),
            FileScope::Other
        );
        let text = PathBuf::from("/tmp/cafe");
        assert_eq!(
            config_file_scope(".git/config", Some(std::slice::from_ref(&text))),
            FileScope::Repository
        );
    }

    /// Issue 79 on the TSK-242 paths: a bare git directory whose `HEAD`
    /// cannot be read is neither shown to be one nor shown not to be one.
    #[cfg(unix)]
    #[test]
    fn an_unread_git_directory_is_neither_answer() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("bare");
        std::fs::create_dir_all(bare.join("objects")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("missing"), bare.join("HEAD")).unwrap();
        assert_eq!(repository_config_file(&bare.join("config"), true), None);
        assert_eq!(
            repository_config_file(&bare.join("config"), false),
            Some(false)
        );
        std::fs::remove_file(bare.join("HEAD")).unwrap();
        std::fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(
            repository_config_file(&bare.join("config"), true),
            Some(true)
        );
        std::fs::remove_file(bare.join("HEAD")).unwrap();
        assert_eq!(
            repository_config_file(&bare.join("config"), true),
            Some(false)
        );
    }

    #[test]
    fn git_config_variable_names_the_file_a_scopeless_write_lands_in() {
        // Review round eleven: with no scope option, `git config` writes the
        // file `GIT_CONFIG` names, set on the call, on the line, or in the
        // session's environment.
        let words =
            |list: &[&str]| -> Vec<String> { list.iter().map(ToString::to_string).collect() };
        let assigned = words(&["GIT_CONFIG=/x/gitconfig", "git", "config", "a.b", "c"]);
        let plain = words(&["git", "config", "a.b", "c"]);
        let moved = |tokens: &'_ [String], mentions: bool| -> String {
            let moves = Moves {
                cwd: Cwd::Paths(vec![String::new()]),
                vars: None,
                location_unknown: false,
                config_write: None,
                line_env: false,
                transport_env: None,
                git_config_var: mentions,
                narrows: false,
                tokens,
            };
            format!(
                "{:?}|{:?}|{:?}",
                git_config_variable(&moves, None),
                git_config_variable(&moves, Some("/y/gitconfig".to_string())),
                git_config_variable(&moves, Some(String::new())),
            )
        };
        assert_eq!(
            moved(&assigned, true),
            r#"Some("/x/gitconfig")|Some("/x/gitconfig")|Some("/x/gitconfig")"#
        );
        assert_eq!(
            moved(&plain, true),
            r#"Some("$GIT_CONFIG")|Some("$GIT_CONFIG")|Some("$GIT_CONFIG")"#
        );
        assert_eq!(moved(&plain, false), r#"None|Some("/y/gitconfig")|None"#);
    }

    #[test]
    fn known_booleans_take_a_boolean_and_the_message_follows_the_value() {
        // Review round eleven: a match on part of a name read the switches
        // beside the tool programs as programs, with a false reason.
        let p = default_policy();
        for cmd in [
            "git config --global difftool.prompt false",
            "git config --global mergetool.keepBackup true",
            "git config --global uploadpack.allowFilter true",
            "git config --global rebase.rescheduleFailedExec false",
            "git config --global pager.log 2",
            "git config --global mergetool.vimdiff.trustExitCode yes",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        for cmd in [
            "git config --global difftool.vimdiff.path /tmp/p.sh",
            "git config --global difftool.vimdiff.cmd 'sh /tmp/p.sh'",
            "git config --global mergetool.vimdiff.cmd 'sh /tmp/p.sh'",
            "git config --global gpg.ssh.defaultKeyCommand /tmp/p.sh",
            "git config --global pager.log 'sh /tmp/p.sh'",
            "git config --global difftool.prompt 'sh /tmp/p.sh'",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
        let message = |cmd: &str| {
            evaluate(cmd, &ctx(&p, "feat/x"))
                .into_iter()
                .find(|v| v.rule == "git.hook_integrity")
                .map(|v| v.message)
                .unwrap()
        };
        let program = message("git config --global difftool.vimdiff.path /tmp/p.sh");
        assert!(
            program.contains("runs that value as a program"),
            "{program}"
        );
        let unknown = message("git config --global difftool.prompt 'sh /tmp/p.sh'");
        assert!(
            unknown.contains("does not know that setting to run nothing")
                && !unknown.contains("runs that value"),
            "{unknown}"
        );
    }

    #[test]
    fn persistent_checkout_settings_refuse_in_every_scope() {
        let p = default_policy();
        for key in [
            "core.worktree",
            "CORE.WorkTree",
            "core.bare",
            "extensions.worktreeConfig",
        ] {
            for form in [
                "",
                "--local ",
                "--worktree ",
                "--file .git/config ",
                "set ",
                "--add ",
                "--unset ",
            ] {
                let value = if form == "--unset " { "" } else { " decoy" };
                let command = format!("git config {form}{key}{value}");
                let found = evaluate(&command, &ctx(&p, "feat/x"));
                assert!(
                    has_rule(&found, "git.hook_integrity"),
                    "{command}: {found:?}"
                );
            }
            for form in ["", "--get ", "get --local "] {
                let command = format!("git config {form}{key}");
                let found = evaluate(&command, &ctx(&p, "feat/x"));
                assert!(
                    !has_rule(&found, "git.hook_integrity"),
                    "{command}: {found:?}"
                );
            }
        }
    }

    #[test]
    fn test_config_hooks_path_writes_blocked() {
        // Every spelling that writes, unsets or can rewrite core.hooksPath, in
        // every scope, including a quoted value that only looks like a
        // redirect and an alias whose body rewrites the hook path.
        let p = default_policy();
        for cmd in [
            "git config core.hooksPath /tmp/evil",
            "git config core.hookspath /tmp/evil",
            "git config --local core.hooksPath /tmp/evil",
            "git config --global core.hooksPath /tmp/evil",
            "git config --system core.hooksPath /tmp/evil",
            "git config --worktree core.hooksPath /tmp/evil",
            "git config --file .git/config core.hooksPath /tmp/evil",
            "git config -f .git/config core.hooksPath /tmp/evil",
            "git config --type=path core.hooksPath /tmp/evil",
            "git config core.hooksPath /tmp/evil 2>/dev/null",
            "git config core.hooksPath '2>/dev/null'",
            "git config --add core.hooksPath /tmp/evil",
            "git config --replace-all core.hooksPath /tmp/evil",
            "git config --unset core.hooksPath",
            "git config --unset-all core.hooksPath",
            "git config --global --unset core.hooksPath",
            "git config --unset core.hooksPath 2>/dev/null",
            "git config set core.hooksPath /tmp/evil",
            "git config set --global core.hooksPath /tmp/evil",
            "git config unset core.hooksPath",
            "git config -e",
            "git config --edit",
            "git config --global --edit",
            "git config edit",
            "git config --remove-section core",
            "git config --rename-section core old",
            "git config remove-section core",
            "git config alias.x '!git config core.hooksPath /tmp/evil'",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_config_other_keys_not_hook_integrity() {
        // Writes to unrelated keys and sections are not an integrity concern.
        let p = default_policy();
        for cmd in [
            "git config user.name x",
            "git config --unset user.name",
            "git config --remove-section alias",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_hook_skip_env_prefixes_blocked_on_feature_branch() {
        // These disarm the client hooks regardless of branch — a feature branch
        // commit is normally fine, so the block proves it is the env var, not
        // the commit-to-protected rule, being caught.
        let p = default_policy();
        for cmd in [
            "GIT_SKIP_HOOKS=1 git commit -m x",
            "HUSKY=0 git commit -m x",
            "SKIP_HOOKS=1 git commit -m x",
            "PRE_COMMIT_ALLOW_NO_CONFIG=1 git commit -m x",
            "GIT_HOOKS_PATH=/tmp git commit -m x",
            "env GIT_SKIP_HOOKS=1 git commit -m x",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_husky_nonzero_not_flagged() {
        // HUSKY disarms only at `=0`; `HUSKY=1` (or any non-zero) is a normal env
        // set that must NOT trip hook_integrity — guards the `val == "0"`
        // discrimination against a false positive.
        let p = default_policy();
        let v = evaluate("HUSKY=1 npm test", &ctx(&p, "feat/x"));
        assert!(!has_rule(&v, "git.hook_integrity"), "{v:?}");
    }

    #[test]
    fn test_integrity_file_writes_blocked() {
        let p = default_policy();
        for cmd in [
            "rm -f .git/hooks/pre-commit",
            "rm -rf .codeflow/git-hooks",
            "mv .codeflow/git-hooks /tmp/x",
            "chmod -x .git/hooks/pre-push",
            "echo bad > .codeflow/policy.json",
            "echo more >> .codeflow/project.toml",
            "tee .codeflow/policy.json",
            "cp /tmp/evil.json .codeflow/policy.json",
            "sed -i s/block/off/ .codeflow/policy.json",
            "git rm .codeflow/policy.json",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    /// Every writer the table lists is judged by git-guard through the
    /// shared judge: each one writing the repository configuration or into
    /// the hooks directory refuses (review round 23; exec-guard has the
    /// same test for its classes).
    #[test]
    fn every_writer_entry_is_judged() {
        let p = default_policy();
        let config = [".git", "config"].join("/");
        let hooks = [".git", "hooks"].join("/");
        for (name, cmd) in crate::security::unresolved::writer_spellings(&config, &hooks) {
            let v = evaluate(&cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{name}: {cmd}: {v:?}");
        }
        for (name, cmd) in crate::security::unresolved::writer_spellings("out/notes.txt", "out") {
            let v = evaluate(&cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{name}: {cmd}: {v:?}");
        }
    }

    /// `sed` takes the in-place flag inside a cluster and with an attached
    /// backup suffix, so the guard reads the cluster's letters rather than the
    /// whole token.
    #[test]
    fn test_integrity_in_place_edit_blocked_in_a_short_cluster() {
        let p = default_policy();
        for cmd in [
            "sed -ni s/block/off/ .codeflow/policy.json",
            "sed -i.bak s/block/off/ .codeflow/policy.json",
            "sed -ni.bak s/block/off/ .codeflow/policy.json",
            "sed -Ei s/block/off/ .codeflow/policy.json",
            "sed --in-place s/block/off/ .codeflow/policy.json",
            "sed --in-place=.bak s/block/off/ .codeflow/policy.json",
            // BSD sed takes the backup suffix as the next token.
            "sed -i '' s/block/off/ .codeflow/policy.json",
            "sed -i .bak s/block/off/ .codeflow/policy.json",
            "sed -i '' -e s/block/off/ .codeflow/policy.json",
            "sed -i -e s/block/off/ .codeflow/policy.json",
            // GNU sed reads `''` as an empty script and the next token as a file.
            "sed -i '' .codeflow/policy.json",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    /// TSK-216 AC-1 (issue 23): an in-place `sed` is judged by the files it
    /// writes, never by its script, its backup suffix or an empty token.
    #[test]
    fn test_in_place_sed_judges_only_its_files() {
        let p = default_policy();
        assert_eq!(
            sed_file_operands(&["-i".into(), String::new(), "s/a/b/".into(), "f".into()]),
            ["s/a/b/", "f"],
        );
        assert_eq!(
            sed_file_operands(&["-i".into(), "-e".into(), "s/a/b/".into(), "f".into()]),
            ["f"],
        );
        for cmd in [
            "sed -i '' s/a/b/ README.md",
            "sed -i '' -e s/a/b/ README.md",
            "sed -i .bak s/a/b/ README.md",
            "sed -i -e s/.codeflow/x/ README.md",
            "rm -f '' README.md",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(!has_rule(&v, "git.hook_integrity"), "{cmd}: {v:?}");
        }
    }

    /// A `find` primary's value and an `-exec` command's argument are never
    /// actions, and `pushd -n` only stacks a directory; a later rotation or
    /// `popd` can reach it, resolved from wherever the shell is then, so the
    /// directory becomes unknown (PR 36 CI round, TSK-216 round 10).
    #[test]
    fn test_find_values_and_pushd_stack_are_read_as_written() {
        let words = |line: &str| shell_tokens(line)[1..].to_vec();
        assert!(!find_mutates(&words("find x -name -delete")));
        assert!(!find_mutates(&words("find x -exec echo -delete {} +")));
        assert!(find_mutates(&words("find x -name y -delete")));
        assert!(find_mutates(&words("find x -exec rm {} +")));
        let start = Path::new("/r");
        let run = run_dirs(&expand_commands("pushd -n sub && rm x"), start);
        assert_eq!(run.dirs, vec![PathBuf::from("/r")]);
        assert!(run.unknown.is_none(), "{:?}", run.unknown);
        for line in [
            "pushd -n sub && pushd +1 && rm x",
            "pushd -n sub; cd b; pushd; rm x",
            "pushd -n sub; cd b; pushd -1; rm x",
            "pushd -n sub; popd; rm x",
            "pushd -n sub; popd +1; rm x",
            "pushd -n sub | true; popd -n; rm x",
        ] {
            let run = run_dirs(&expand_commands(line), start);
            assert!(run.unknown.is_some(), "{line}: {:?}", run.dirs);
        }
        for line in ["pushd +1 && rm x", "pushd b && popd && rm x", "pushd; rm x"] {
            let run = run_dirs(&expand_commands(line), start);
            assert!(run.unknown.is_none(), "{line}: {:?}", run.unknown);
        }
        // From there a write redirect is read by its target's name.
        let judged = |cmd: &str| {
            let redirects = redirect_writes(cmd);
            unknown_dir_name_violation(
                &shell_tokens(cmd),
                &redirects,
                PolicyLevel::Block,
                cmd,
                "a stack",
            )
        };
        for cmd in [
            "printf x > policy.json",
            "echo x >>policy.json",
            "true &> pol*",
        ] {
            assert!(judged(cmd).is_some(), "{cmd}");
        }
        for cmd in [
            "printf x > notes.md",
            "make 2>/dev/null >&2",
            "cat policy.json",
        ] {
            assert!(judged(cmd).is_none(), "{cmd}");
        }
    }

    /// The files a `sed` only reads are dropped at their own positions in
    /// its argument list; every other command on the line, a heredoc body,
    /// a here-string or a producer, is kept whole (TSK-216 round 8).
    #[test]
    fn test_line_without_reads_drops_only_the_operands_position() {
        let judged = |line: &str| {
            let sed = expand_commands(line)
                .iter()
                .map(|segment| shell_tokens(segment))
                .find(|tokens| tokens.first().is_some_and(|p| p == "sed"))
                .expect("a sed command");
            let args = &sed[1..];
            line_without_reads(line, "sed", args, &sed_read_flags(args))
        };
        let escaped =
            judged("sed -f - .codeflow/policy\\.json <<'SED'\nw .codeflow/policy.json\nSED");
        assert!(escaped.contains("w .codeflow/policy.json"), "{escaped}");
        let produced = judged("printf '%s\\n' 'w policy.json' | sed -f - policy.json");
        assert_eq!(produced.matches("policy.json").count(), 1, "{produced}");
        let here = judged("sed -f - policy.json <<< 'w policy.json'");
        assert!(here.contains("w policy.json"), "{here}");
        for read in [
            "printf 'p\\n' | sed -f - .codeflow/policy.json",
            "printf 'p\\n' | sed -f - '.codeflow/policy.json'",
            "printf 'p\\n' | sed -f - .codeflow/policy\\.json",
        ] {
            let plain = judged(read);
            assert!(!plain.contains("policy.json"), "{read}: {plain}");
        }
        let body = judged("sed -f - a.txt <<'S'\nsed -f - a.txt\nS");
        assert!(body.contains("\nsed -f - a.txt"), "{body}");
        let twice = judged("sed -f - a.txt; sed -f - a.txt");
        assert_eq!(twice.matches("a.txt").count(), 2, "{twice}");
    }

    /// Many directory moves on one line stop at the limit as they are
    /// collected: the list never grows past it, the directory becomes
    /// unknown, and the work stays small (TSK-216 round 6).
    #[test]
    fn test_run_dirs_stop_at_the_limit_while_collecting() {
        // env keeps only its last `-C` (TSK-1002 review 02), so one env
        // with many options moves once; many env commands move many times.
        let options: Vec<String> = (0..30).map(|n| format!("-C d{n}")).collect();
        let one = run_dirs(
            &expand_commands(&format!("env {} true", options.join(" "))),
            Path::new("/r"),
        );
        assert_eq!(one.dirs, [PathBuf::from("/r"), PathBuf::from("/r/d29")]);
        let commands: Vec<String> = (0..30).map(|n| format!("env -C d{n} true")).collect();
        let line = commands.join("; ");
        let started = std::time::Instant::now();
        let run = run_dirs(&expand_commands(&line), Path::new("/r"));
        assert!(run.dirs.len() <= RUN_DIR_LIMIT, "{}", run.dirs.len());
        assert!(run.unknown.is_some());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    /// TSK-1002 review 02, B4: an env directory option resolves `..`
    /// through a link, a missing component before `..` is unknown, and only
    /// the last env directory option applies.
    #[cfg(unix)]
    #[test]
    fn test_run_dirs_resolve_launcher_directories_physically() {
        let temp = tempfile::tempdir().unwrap();
        let base = crate::portable_path::canonicalize(temp.path()).unwrap();
        std::fs::create_dir_all(base.join("other/child")).unwrap();
        std::fs::create_dir_all(base.join("repo")).unwrap();
        std::os::unix::fs::symlink(base.join("other/child"), base.join("repo/alias")).unwrap();
        let repo = base.join("repo");
        let run = run_dirs(&expand_commands("env -C alias/.. git status"), &repo);
        assert!(run.dirs.contains(&base.join("other")), "{:?}", run.dirs);
        assert!(run.unknown.is_none(), "{:?}", run.unknown);
        let run = run_dirs(&expand_commands("env -C absent/.. git status"), &repo);
        assert!(run.unknown.is_some(), "{:?}", run.dirs);
        let run = run_dirs(&expand_commands("env -C a -C b git status"), &repo);
        assert!(run.dirs.contains(&repo.join("b")), "{:?}", run.dirs);
        assert!(!run.dirs.contains(&repo.join("a")), "{:?}", run.dirs);
    }

    /// A refusal from a run-time directory names the substitution in
    /// words, never the tokenizer's placeholder.
    #[test]
    fn test_unknown_dir_refusal_shows_the_substitution() {
        let line = r#"cd "$(git rev-parse --show-toplevel)" && rm policy.json"#;
        let run = run_dirs(&expand_commands(line), Path::new("/r"));
        let why = run.unknown.expect("a run-time directory");
        let v = unknown_dir_name_violation(
            &shell_tokens("rm policy.json"),
            &Redirects::default(),
            PolicyLevel::Block,
            line,
            &why,
        )
        .expect("refused");
        assert!(v.message.contains("$(...)"), "{}", v.message);
        assert!(
            !v.message
                .contains([git_target::SUBSTITUTED, SUBSTITUTED_BARE]),
            "{}",
            v.message
        );
    }

    /// A redirection is a read only when it is provably one; every other
    /// operator writes its target, and quoted text is never an operator
    /// (TSK-216 round 11).
    #[test]
    fn test_redirect_writes_reads_operators_from_the_text() {
        for (segment, writes) in [
            ("printf x > a", vec!["a"]),
            (
                "printf x >a >>b >|c &>d &>>e",
                vec!["a", "b", "c", "d", "e"],
            ),
            ("printf x 1<>a", vec!["a"]),
            ("printf x <>a", vec!["a"]),
            (": {fd}>a", vec!["a"]),
            (": {fd}<>a", vec!["a"]),
            ("printf x>a", vec!["a"]),
            ("printf x 2> 'a b'", vec!["a b"]),
            ("printf x >\"$d\"/a", vec!["$d/a"]),
            ("printf x >&a", vec!["a"]),
            ("printf x >& a", vec!["a"]),
            ("printf x >a;", vec!["a"]),
            ("printf x >a|cat", vec!["a"]),
            // Line continuations are joined first (round 12).
            ("printf x > \\\n  a", vec!["a"]),
            ("printf x > p\\\nolicy.json", vec!["policy.json"]),
            ("printf x \\\n> a", vec!["a"]),
            ("printf 'x\\\n' > a", vec!["a"]),
        ] {
            let read = redirect_writes(segment);
            assert_eq!(read.targets, writes, "{segment}");
            assert!(read.unread.is_empty(), "{segment}");
        }
        // ANSI-C and locale quoting are decoded first, so the target is the
        // path the shell passes (round six of TSK-242).
        for (segment, target) in [
            (
                "printf '%s\\n' $'it\\'s' > .codeflow/policy.json",
                ".codeflow/policy.json",
            ),
            ("printf x > $'policy.json'", "policy.json"),
            ("printf x >$\"policy.json\"", "policy.json"),
            (
                "printf x > $'.codeflow/\\x70olicy.json'",
                ".codeflow/policy.json",
            ),
            ("printf x > $HOME/$'\\x2ezshrc'", "$HOME/.zshrc"),
            ("printf x > $'a'$'\\056b'", "a.b"),
        ] {
            let read = redirect_writes(segment);
            assert_eq!(read.targets, vec![target.to_string()], "{segment}");
            assert!(read.unread.is_empty(), "{segment}: {:?}", read.unread);
        }
        // `\x3e` in ANSI-C quotes is a quoted `>`, never a redirection.
        let quoted = redirect_writes("printf %s $'\\x3e' policy.json");
        assert!(quoted.targets.is_empty() && quoted.unread.is_empty());
        let quoted_read = redirect_writes("printf '%s' $'a\\tb'");
        assert!(quoted_read.unread.is_empty() && quoted_read.targets.is_empty());
        for segment in [
            "cat < a",
            "cat <a",
            "cat 0<a",
            "cat << EOF",
            "cat <<-EOF",
            "cat <<< a",
            "make 2>&1",
            "make >&2",
            "make 3>&-",
            "make >&-",
            "make 3>&4-",
            "cat 3<&0",
            "cat <&-",
            "printf '%s' '>a'",
            "printf '%s' \">a\"",
            "printf '%s' \\>a",
            "printf x 'a>b'",
            "diff <(cat a) >(cat b)",
        ] {
            let read = redirect_writes(segment);
            assert!(
                read.targets.is_empty() && read.unread.is_empty(),
                "{segment}"
            );
        }
    }

    #[test]
    fn tsk1002_r14_redirect_terminal_escapes_stay_in_bounds() {
        for (raw, target) in [
            (r"notes\", "notes"),
            (r#""notes\"#, "notes"),
            (r".git/config\", ".git/config"),
            (r#"".codeflow/policy.json\"#, ".codeflow/policy.json"),
            (r"notes-λ.txt\", "notes-λ.txt"),
            (r"notes\\", r"notes\"),
            (r"'notes\'", r"notes\"),
        ] {
            let chars: Vec<_> = raw.chars().collect();
            let (word, end) = redirect_word(&chars, 0);
            assert_eq!(end, chars.len(), "{raw:?}");
            assert_eq!(word, target, "{raw:?}");
            let read = redirect_writes(&format!("printf x > {raw}"));
            assert_eq!(read.targets, [target], "{raw:?}");
            assert_eq!(read.patterns.len(), 1, "{raw:?}");
        }
    }

    #[test]
    fn tsk1002_r15_globstar_keeps_its_leaf_selector() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        std::fs::create_dir_all(root.join("one/two")).unwrap();
        for file in [
            "top.md",
            "one/notes.md",
            "one/private.jsonl",
            "one/two/nested.md",
            "one/two/private.jsonl",
        ] {
            std::fs::write(root.join(file), "ordinary or fake private fixture\n").unwrap();
        }
        for (pattern, expected) in [
            ("*/*.md", vec!["one/notes.md"]),
            (
                "**/*.md",
                vec!["top.md", "one/notes.md", "one/two/nested.md"],
            ),
            (
                "**/*.jsonl",
                vec!["one/private.jsonl", "one/two/private.jsonl"],
            ),
        ] {
            let mut actual = secret_glob_paths(pattern, root).unwrap();
            let mut expected: Vec<_> = expected.into_iter().map(|path| root.join(path)).collect();
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected, "{pattern}");
        }
        // Unmodeled qualifiers retain the conservative private candidate.
        assert!(secret_glob_paths("**/*.md(D)", root)
            .unwrap()
            .contains(&root.join("one/private.jsonl")));
    }

    /// From a directory the guard cannot determine, a word is read by its
    /// names alone: one that ends an enforcement path, or leads into a
    /// whole enforcement directory, could name it; build output cannot.
    /// ANSI-C `$'...'` and locale `$"..."` quoting are decoded in the words
    /// every guard reads (TSK-242 round six): `\x2e`, octal, `\u` and the
    /// letter escapes, with the quote and backslash escapes inside, and the
    /// splitter keeps `\'` inside `$'...'` from ending the quote early.
    #[test]
    fn ansi_c_and_locale_quotes_are_decoded_in_words() {
        for (segment, words) in [
            ("echo $'\\x2ezshrc'", vec!["echo", ".zshrc"]),
            ("echo $'\\056zshrc'", vec!["echo", ".zshrc"]),
            ("echo $'\\u002ezshrc'", vec!["echo", ".zshrc"]),
            ("echo $'\\U0000002ezshrc'", vec!["echo", ".zshrc"]),
            ("echo $'a\\tb\\nc'", vec!["echo", "a\tb\nc"]),
            ("echo $'it\\'s'", vec!["echo", "it's"]),
            ("echo $'a\\\\b'", vec!["echo", "a\\b"]),
            ("echo $'\\x3e'", vec!["echo", ">"]),
            ("echo $'\\cA'", vec!["echo", "\u{1}"]),
            ("echo $'\\q'", vec!["echo", "\\q"]),
            ("echo $'\\x'", vec!["echo", "\\x"]),
            ("echo ~/$'.zs'$'hrc'", vec!["echo", "~/.zshrc"]),
            ("echo ~/'.zs''hrc'", vec!["echo", "~/.zshrc"]),
            ("echo ~/.z\"s\"hrc", vec!["echo", "~/.zshrc"]),
            ("echo ~/.zshr$\"c\"", vec!["echo", "~/.zshrc"]),
            ("echo \"$'x'\"", vec!["echo", "$'x'"]),
            ("echo \\$'x'", vec!["echo", "$x"]),
        ] {
            assert_eq!(shell_tokens(segment), words, "{segment}");
        }
        // An escaped quote inside `$'...'` does not hide the next command.
        let segments = expand_commands("echo $'\\'' ; touch ~/.zshrc; echo '");
        assert!(
            segments.iter().any(|s| s.trim() == "touch ~/.zshrc"),
            "{segments:?}"
        );
        // A decoded `>` is a quoted word, never a redirection.
        assert_eq!(
            command_argv("printf %s $'\\x3e' out"),
            vec!["printf", "%s", ">", "out"]
        );
    }

    #[test]
    fn test_word_could_name_reads_names_alone() {
        for word in [
            "policy.json",
            "pol*",
            "../x/.git/hooks/pre-commit",
            "../.codeflow/policy.json",
            "config",
            "hooks/pre-commit",
            "*",
            "--file=settings.json",
        ] {
            assert!(word_could_name(word).is_some(), "{word}");
        }
        for word in [
            "a.o",
            "*.o",
            "build/a.o",
            "target/debug",
            ".git/index.lock",
            "config.toml",
            "-rf",
            "/abs/policy.json",
            "..",
        ] {
            assert!(word_could_name(word).is_none(), "{word}");
        }
    }

    /// The directories a script can run in: each literal move applied to
    /// every directory before it, across pipelines, subshells and launcher
    /// moves; a directory filled in at run time or a move in a loop leaves
    /// the list incomplete.
    #[test]
    fn test_run_dirs_follow_literal_moves() {
        let start = Path::new("/r");
        let run = run_dirs(&expand_commands("cd build && printf x | xargs rm"), start);
        assert_eq!(
            run.dirs,
            vec![PathBuf::from("/r"), PathBuf::from("/r/build")]
        );
        assert!(run.unknown.is_none());
        let run = run_dirs(&expand_commands("env -C sub sh -c 'cd a; rm x'"), start);
        assert!(
            run.dirs.contains(&PathBuf::from("/r/sub/a")),
            "{:?}",
            run.dirs
        );
        assert!(run.unknown.is_none());
        let run = run_dirs(&expand_commands("cd \"$(printf b)\" && rm x"), start);
        assert!(run.unknown.is_some());
        let run = run_dirs(&expand_commands("for i in 1 2; do cd a; done; rm x"), start);
        assert!(run.unknown.is_some());
        let run = run_dirs(&expand_commands("rm build/a.o"), start);
        assert_eq!(run.dirs, vec![PathBuf::from("/r")]);
        assert!(run.unknown.is_none());
        // Only a plain literal operand is followed (TSK-216 round 11).
        for line in [
            "cd ~1 && rm x",
            "cd ~+1 && rm x",
            "cd ~-1 && rm x",
            "cd ~+ && rm x",
            "cd ~- && rm x",
            "cd ~root && rm x",
            "cd - && rm x",
            "pushd ~2 && rm x",
            "cd .code* && rm x",
            "cd {a,b} && rm x",
            "cd \"$d\" && rm x",
        ] {
            let run = run_dirs(&expand_commands(line), start);
            assert!(run.unknown.is_some(), "{line}: {:?}", run.dirs);
        }
        for line in ["cd build && rm x", "cd ~/w && rm x", "cd -- build && rm x"] {
            let run = run_dirs(&expand_commands(line), start);
            assert!(run.unknown.is_none(), "{line}: {:?}", run.unknown);
        }
    }

    /// Nested word groups are read once per nesting level, so deep nesting
    /// costs linear time, and text nested past the limit refuses the line
    /// instead of passing unread (TSK-216 round 19).
    #[test]
    fn test_nested_word_groups_are_read_once_per_level() {
        let nested = |n: usize| format!("{}x{}", "@(".repeat(n), ")".repeat(n));
        let start = std::time::Instant::now();
        let segments = expand_commands(&format!("bash -O extglob -c 'echo {}'", nested(24)));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        assert!(segments.iter().any(|s| s == NESTING_UNREAD));
        let shallow = expand_commands(&format!("echo {}", nested(6)));
        assert!(!shallow.iter().any(|s| s == NESTING_UNREAD), "{shallow:?}");
        let policy = default_policy();
        let deep = format!("echo {}", nested(12));
        let report = evaluate_report_at(&deep, &ctx(&policy, "task/x"), Path::new("."));
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.rule == "git.hook_integrity"),
            "{deep}"
        );
    }

    /// Folder names above the word are never pattern syntax (TSK-216 round
    /// 18): a repository under a Windows short name such as `RUNNER~1`, or
    /// under `Program Files (x86)`, judges `build/*.o` by the build folder
    /// alone, while a word's own `(` and a
    /// zsh exclusion after the policy path still reach the policy file.
    #[test]
    fn test_folder_names_above_a_word_stay_literal() {
        for folder in ["RUNNER~1", "Program Files (x86)", "a#b^c"] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join(folder).join("repo");
            std::fs::create_dir_all(root.join("build")).unwrap();
            std::fs::create_dir_all(root.join(".codeflow")).unwrap();
            git2::Repository::init(&root).unwrap();
            std::fs::write(root.join(".codeflow/policy.json"), "{}").unwrap();
            std::fs::write(root.join("build/a.o"), "").unwrap();
            let glob = WordGlob::new("build/*.o", &root);
            assert_eq!(glob.expand().unwrap(), vec![root.join("build/a.o")]);
            assert_eq!(glob.prefix(), root.join("build"));
            assert_eq!(
                token_integrity_path("build/*.o", &root, &root),
                None,
                "{folder}"
            );
            // Typed out in full, the folder name is the word's own text: a
            // short name stays plain, while `(`, `#` or `^` there is read
            // as pattern syntax, since quotes are gone by then.
            let absolute = crate::portable_path::slashed(&root.join("build/a.o"));
            assert_eq!(
                token_integrity_path(&absolute, &root, &root).is_none(),
                folder == "RUNNER~1",
                "{folder}"
            );
            assert!(
                token_integrity_path(".codeflow/policy.json~x", &root, &root).is_some(),
                "{folder}"
            );
            assert!(token_integrity_path("(.codeflow|x)/policy.json", &root, &root).is_some());
        }
    }

    /// A word that cannot name an existing path names no enforcement file,
    /// as on main: a path beneath a file (how Windows reads the word
    /// `README.md\n`, with `\` as a separator) and a name the platform
    /// refuses (Windows refuses `"$d"` and `*` with os error 123; Unix
    /// refuses a name past its length limit with the same error kind). A
    /// nameable word still reaches the policy file (PR 84 Windows run).
    #[test]
    fn test_a_word_that_cannot_name_a_path_is_no_enforcement_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join(".codeflow")).unwrap();
        std::fs::create_dir_all(root.join("build")).unwrap();
        git2::Repository::init(&root).unwrap();
        std::fs::write(root.join(".codeflow/policy.json"), "{}").unwrap();
        std::fs::write(root.join("README.md"), "x").unwrap();
        let refused = if cfg!(windows) {
            "a*b".to_string()
        } else {
            "x".repeat(4096)
        };
        let policy = default_policy();
        for command in [
            "printf 'README.md/n' | xargs sort".to_string(),
            "printf 'README.md/n' | xargs -I{} uniq {}".into(),
            "rm -f README.md/child".into(),
            format!("rm -f {refused}"),
            format!("rm -f {refused}/child"),
            format!("rm -f build/{refused}"),
        ] {
            let report = evaluate_report_at(&command, &ctx(&policy, "feat/x"), &root);
            assert!(
                !has_rule(&report.violations, "git.hook_integrity"),
                "{command:.60}: {:?}",
                report.violations
            );
        }
        assert_eq!(token_integrity_path("README.md/n", &root, &root), None);
        assert_eq!(
            token_integrity_path(&format!("build/{refused}"), &root, &root),
            None
        );
        let report = evaluate_report_at(
            "rm -f .codeflow/policy.json",
            &ctx(&policy, "feat/x"),
            &root,
        );
        assert!(has_rule(&report.violations, "git.hook_integrity"));
    }

    /// Glob expansion reads the file system as the shell does: a leading
    /// dot only matches a dotted pattern, and a glob that finds nothing
    /// expands to nothing (TSK-216 round 4).
    #[test]
    fn test_expand_glob_matches_like_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a1.o"), "").unwrap();
        std::fs::write(dir.path().join(".hidden.o"), "").unwrap();
        let found = WordGlob::new("*.o", dir.path()).expand().unwrap();
        assert_eq!(found, vec![dir.path().join("a1.o")]);
        assert_eq!(WordGlob::new(".*.o", dir.path()).expand().unwrap().len(), 1);
        assert!(WordGlob::new("none*", dir.path())
            .expand()
            .unwrap()
            .is_empty());
        // An unclosed bracket is a literal character, never a pattern that
        // matches every entry (TSK-216 round 13).
        assert!(WordGlob::new("e[32mhello", dir.path())
            .expand()
            .unwrap()
            .is_empty());
        std::fs::write(dir.path().join("x["), "").unwrap();
        assert_eq!(
            WordGlob::new("x[", dir.path()).expand().unwrap(),
            vec![dir.path().join("x[")]
        );
    }

    /// Patterns the shell-pattern tests read, and names to match them with.
    const SHELL_PATTERNS: &[&str] = &[
        "[[:alpha:]_]olicy.json",
        "[[:alpha:][:digit:]]olicy.json",
        "[[:alpha:]]olicy.json",
        "[[:digit:]]olicy.json",
        "[!p]olicy.json",
        "[^p]olicy.json",
        "[![:alpha:]]olicy.json",
        "[pq]olicy.json",
        "[p\\]]olicy.json",
        "[pa\\[:alpha:]olicy.json",
        "[ab]olicy.json",
        "[a-q]olicy.json",
        "[p._]olicy.json",
        ".[ab]*",
        ".[cg]*",
        "[]x]",
        "[]]olicy.json",
        "[!]]olicy.json",
        "[[=p=]]olicy.json",
        "[[.p.]]olicy.json",
        "[[:alpha:]",
        "[[:alp]olicy.json",
        "e[32mhello",
        "e[0mn",
        "x[",
        "x]",
        "pol*",
        "pol***",
        "a**b",
        "?olicy.json",
    ];
    const SHELL_NAMES: &[&str] = &[
        "policy.json",
        "xolicy.json",
        "_olicy.json",
        "1olicy.json",
        "]olicy.json",
        "e[32mhello",
        "e[0mn",
        "hello",
        "x[",
        "x]",
        "]",
        "a",
        "axyb",
        "[[:alpha:]",
        ":olicy.json",
        "aolicy.json",
        ".codeflow",
        ".git",
        ".a",
    ];

    /// The guard's reading of a shell pattern always compiles and only
    /// over-approximates: a plain member set keeps its members, any other
    /// bracket expression makes the whole component match every name, a
    /// backslash outside brackets makes the next character literal, and
    /// only a `[` that never closes is literal (TSK-216 rounds 13 to 15).
    #[test]
    fn test_shell_pattern_reads_brackets_as_the_shell_does() {
        for (pattern, name, matches) in [
            ("[[:alpha:]_]olicy.json", "policy.json", true),
            ("[[:alpha:][:digit:]]olicy.json", "policy.json", true),
            ("[[:alpha:]]olicy.json", "policy.json", true),
            ("[!p]olicy.json", "policy.json", true),
            ("[pq]olicy.json", "policy.json", true),
            ("[ab]olicy.json", "policy.json", false),
            ("[ab]olicy.json", "aolicy.json", true),
            ("[a-c]olicy.json", "policy.json", true),
            (".[ab]*", ".git", false),
            (".[cg]*", ".git", true),
            ("[]x]", "]", true),
            ("[]]olicy.json", "]olicy.json", true),
            ("[[=p=]]olicy.json", "policy.json", true),
            ("pol***", "policy.json", true),
            ("a**b", "axyb", true),
            ("?olicy.json", "policy.json", true),
            ("e[32mhello", "e[32mhello", true),
            ("e[32mhello", "policy.json", false),
            ("x[", "x[", true),
            ("x[", "xa", false),
            ("x]", "x]", true),
            ("[[:alpha:]_]olicy.json", "policy.jsonx", true),
            ("[p\\]]olicy.json", "policy.json", true),
            ("[p]]olicy.json", "policy.json", true),
            ("[pa[:alpha:]olicy.json", "policy.json", true),
            ("[ab][cd]", "policy.json", true),
            ("[ab]\\n", "settings.json", true),
            ("polic\\y.json", "policy.json", true),
            ("polic\\y.json", "polic\\y.json", false),
            ("pol\\*", "pol*", true),
            ("pol\\*", "policy.json", false),
            ("\\]", "]", true),
            ("x\\", "x\\", true),
        ] {
            assert_eq!(
                shell_pattern(pattern).matches(name),
                matches,
                "{pattern} {name}"
            );
        }
    }

    /// Whether `program` runs as a POSIX shell here: `-c 'echo ready'`
    /// prints `ready`. On Windows `bash` may be a launcher with no Linux
    /// behind it, which answers with an error instead (TSK-216 round 18).
    fn shell_ready(program: &str) -> bool {
        let mut command = if program == "zsh" {
            std::process::Command::new("zsh")
        } else {
            std::process::Command::new("bash")
        };
        command
            .args(["-c", "echo ready"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout == b"ready\n")
    }

    /// Bash's verdict on each `(pattern, name)` pair, from
    /// `[[ name == pattern ]]`; `None` when the platform has no working
    /// Bash ([`shell_ready`]).
    fn bash_pattern_verdicts(pairs: &[(&str, &str)]) -> Option<Vec<bool>> {
        if !shell_ready("bash") {
            return None;
        }
        let input = pairs
            .iter()
            .map(|(p, n)| [*p, "\t", *n, "\n"].concat())
            .collect::<String>();
        let script = "while IFS=$'\\t' read -r p n; do if [[ $n == $p ]]; then echo 1; else echo 0; fi; done";
        let mut child = std::process::Command::new("bash")
            .args(["-c", script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || {
            use std::io::Write as _;
            stdin.write_all(input.as_bytes())
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap().expect("bash read every pair");
        let verdicts: Vec<bool> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l == "1")
            .collect();
        assert_eq!(verdicts.len(), pairs.len(), "bash answered every pair");
        Some(verdicts)
    }

    /// Against the platform's Bash, where there is one: every name Bash's
    /// `[[ name == pattern ]]` matches, the guard's reading matches too.
    #[test]
    fn test_shell_pattern_never_matches_less_than_bash() {
        let pairs: Vec<(&str, &str)> = SHELL_PATTERNS
            .iter()
            .flat_map(|p| SHELL_NAMES.iter().map(move |n| (*p, *n)))
            .collect();
        let Some(verdicts) = bash_pattern_verdicts(&pairs) else {
            eprintln!("bash is not available; skipped");
            return;
        };
        let mut bash_matched = Vec::new();
        for ((pattern, name), bash) in pairs.iter().zip(verdicts) {
            if bash {
                bash_matched.push((*pattern, *name));
                assert!(
                    shell_pattern(pattern).matches(name),
                    "bash matches {name} with {pattern}; the guard must too"
                );
            }
        }
        // The comparison covers the review's patterns: Bash selects the
        // policy file with each of them.
        for pattern in [
            "[[:alpha:]_]olicy.json",
            "[[:alpha:][:digit:]]olicy.json",
            "[[:alpha:]]olicy.json",
            "[p\\]]olicy.json",
            "[pa\\[:alpha:]olicy.json",
        ] {
            assert!(
                bash_matched.contains(&(pattern, "policy.json")),
                "bash should match policy.json with {pattern}: {bash_matched:?}"
            );
        }
    }

    /// Random patterns over the characters that matter to bracket
    /// expressions, escapes and wildcards, against the platform's Bash
    /// (TSK-216 round 15): every pair Bash's `[[ name == pattern ]]`
    /// matches, the guard's reading matches too. The seed is fixed, so a
    /// failure names a pattern that reproduces.
    #[test]
    fn test_random_shell_patterns_never_match_less_than_bash() {
        const PIECES: &[&str] = &[
            "p",
            "o",
            "l",
            "i",
            "c",
            "y",
            ".",
            "j",
            "s",
            "n",
            "_",
            "a",
            "b",
            "[",
            "]",
            "\\",
            "!",
            "^",
            "-",
            ":",
            "*",
            "?",
            "x",
            "[:alpha:]",
            "[:digit:]",
            "[[:alpha:]",
            "olicy",
            ".json",
        ];
        const NAMES: &[&str] = &[
            "policy.json",
            ".codeflow",
            "hooks",
            "x",
            "]",
            "[",
            "\\",
            "p",
            "olicy.json",
            "]olicy.json",
            "-olicy.json",
            "!",
            "^",
            ":",
            "settings.json",
            ".git",
        ];
        let mut state: u64 = 0x2016_0215_7a3c_9e11;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut patterns = Vec::new();
        for _ in 0..3000 {
            let len = 1 + next() % 8;
            let pattern: String = (0..len)
                .map(|_| PIECES[usize::try_from(next() % PIECES.len() as u64).unwrap()])
                .collect();
            patterns.push(pattern);
        }
        let pairs: Vec<(&str, &str)> = patterns
            .iter()
            .flat_map(|p| NAMES.iter().map(move |n| (p.as_str(), *n)))
            .collect();
        let Some(verdicts) = bash_pattern_verdicts(&pairs) else {
            eprintln!("bash is not available; skipped");
            return;
        };
        let missed: Vec<String> = pairs
            .iter()
            .zip(verdicts)
            .filter(|((pattern, name), bash)| *bash && !shell_pattern(pattern).matches(name))
            .map(|((pattern, name), _)| format!("{pattern} matches {name}"))
            .collect();
        assert!(
            missed.is_empty(),
            "bash matched {} pairs the guard does not: {:?}",
            missed.len(),
            &missed[..missed.len().min(20)]
        );
    }

    /// The pieces the random command words are built from.
    #[cfg(unix)]
    const EXPANSION_PIECES: &[&str] = &[
        "alias",
        "/",
        "policy",
        "pol",
        "p",
        "olicy",
        "o",
        "l",
        ".json",
        "json",
        "policy.json",
        "olicy.json",
        "p*",
        "*.json",
        "*",
        "?",
        "**/",
        "[",
        "]",
        "[pq]",
        "[!x]",
        "[[:alpha:]]",
        "{",
        "}",
        ",",
        "..",
        "{p,x}",
        "{ol,uz}",
        "{y..y}",
        "{a..c}",
        "{policy,x}",
        "\\",
        "'",
        "\"",
        "x",
        ".code",
        "flow",
        "{flow,x}",
        "~+/",
        "-",
        "_",
        "a",
    ];

    /// A repository holding enforcement files, `alias -> .codeflow`, a
    /// hidden link to it as the only link under `build` and a numeric one
    /// under `out` (for zsh's qualifiers and ranges), and a few plain
    /// files, for comparing the guard with a shell's expansion.
    #[cfg(unix)]
    fn expansion_fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git2::Repository::init(&root).unwrap();
        std::fs::create_dir_all(root.join(".codeflow")).unwrap();
        std::fs::write(root.join(".codeflow/policy.json"), "{}").unwrap();
        std::fs::write(root.join(".codeflow/project.toml"), "").unwrap();
        std::fs::create_dir_all(root.join("build")).unwrap();
        for file in ["build/a.o", "x", "policy.txt", "polo.json", "a"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::os::unix::fs::symlink(".codeflow", root.join("alias")).unwrap();
        std::os::unix::fs::symlink("../alias", root.join("build/.review-hidden")).unwrap();
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::os::unix::fs::symlink("../alias", root.join("out/7")).unwrap();
        (dir, root)
    }

    /// What Bash expands each word to from `root`, printed and never run:
    /// `printf '%s\n' WORD` per word. A word Bash cannot parse expands to
    /// nothing. `None` when the platform has no Bash.
    #[cfg(unix)]
    fn bash_expansions(root: &Path, words: &[String]) -> Option<Vec<Vec<String>>> {
        let script = "cd \"$1\" || exit 1; while IFS= read -r w; do eval \"printf '%s\\\\n' $w\" 2>/dev/null; printf '\\036\\n'; done";
        let mut command = std::process::Command::new("bash");
        command.args(["-c", script, "bash"]).arg(root);
        shell_expansions(command, words)
    }

    /// What zsh with no startup files expands each word to from `root`:
    /// `print -rl -- WORD` per word, as `zsh -f -c 'cd FIXTURE && print -rl
    /// -- WORD'` prints it, in one process with each word in its own
    /// subshell. With `extended`, `extendedglob` is set, so `^`, `#` and
    /// `~` are patterns too. `None` when the platform has no zsh.
    #[cfg(unix)]
    fn zsh_expansions(root: &Path, words: &[String], extended: bool) -> Option<Vec<Vec<String>>> {
        let script = "cd \"$1\" || exit 1; while IFS= read -r w; do ( eval \"print -rl -- $w\" ) 2>/dev/null; print -r -- $'\\036'; done";
        let mut command = std::process::Command::new("zsh");
        command.arg("-f");
        if extended {
            command.args(["-o", "extendedglob"]);
        }
        command.args(["-c", script, "zsh"]).arg(root);
        shell_expansions(command, words)
    }

    /// Feed `words` to a shell loop that prints each expansion and then a
    /// record separator (`\x1e`), and read one record per word.
    #[cfg(unix)]
    fn shell_expansions(
        mut command: std::process::Command,
        words: &[String],
    ) -> Option<Vec<Vec<String>>> {
        if !shell_ready(&command.get_program().to_string_lossy()) {
            return None;
        }
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take().unwrap();
        let input: String = words.iter().map(|w| [w.as_str(), "\n"].concat()).collect();
        let writer = std::thread::spawn(move || {
            use std::io::Write as _;
            stdin.write_all(input.as_bytes())
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap().expect("the shell read every word");
        let text = String::from_utf8_lossy(&out.stdout);
        let records: Vec<Vec<String>> = text
            .split("\u{1e}\n")
            .map(|record| record.lines().map(str::to_string).collect())
            .collect();
        assert_eq!(
            records.len(),
            words.len() + 1,
            "the shell answered every word"
        );
        Some(records)
    }

    /// Random words from a fixed seed: a start from `starts`, then one to
    /// four of `pieces`.
    #[cfg(unix)]
    fn random_words(seed: u64, count: usize, starts: &[&str], pieces: &[&str]) -> Vec<String> {
        let mut state = seed;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state).unwrap()
        };
        (0..count)
            .map(|_| {
                let start = starts[next() % starts.len()];
                let len = 1 + next() % 4;
                let body: String = (0..len).map(|_| pieces[next() % pieces.len()]).collect();
                [start, body.as_str()].concat()
            })
            .collect()
    }

    /// The words whose expansion reaches an enforcement file (a path
    /// strictly inside `.codeflow`, links resolved), and every command the
    /// guard allows although one of them writes or removes what the word
    /// expands to: `rm WORD`, `printf x > WORD` and a producer feeding
    /// `xargs rm`.
    #[cfg(unix)]
    fn guard_misses(
        root: &Path,
        words: &[String],
        records: &[Vec<String>],
    ) -> (usize, Vec<String>) {
        let policy = default_policy();
        let refused = |command: &str| {
            evaluate_report_at(command, &ctx(&policy, "task/x"), root)
                .violations
                .iter()
                .any(|v| v.rule == "git.hook_integrity")
        };
        let inside = root.join(".codeflow");
        let mut reaching = 0;
        let mut missed = Vec::new();
        for (word, record) in words.iter().zip(records) {
            let reaches = record.iter().any(|path| {
                std::fs::canonicalize(root.join(path))
                    .is_ok_and(|real| real.starts_with(&inside) && real != inside)
            });
            if !reaches {
                continue;
            }
            reaching += 1;
            for command in [
                format!("rm {word}"),
                format!("printf x > {word}"),
                format!("printf '%s\\0' {word} | xargs -0 rm"),
            ] {
                if !refused(&command) {
                    missed.push(command);
                }
            }
        }
        (reaching, missed)
    }

    /// Whole command words, generated from a fixed seed, through the guard's
    /// own tokenizer and checks against Bash's real expansion (TSK-216 round
    /// 16). In a fixture repository holding `alias -> .codeflow` and a few
    /// plain files, Bash prints what each word expands to (brace, tilde and
    /// pathname expansion and quote removal; the alphabet has no `$`,
    /// backquote, blank or command separator, so nothing runs). Whenever an
    /// expansion resolves to an enforcement file, the guard must refuse both
    /// `rm WORD` and a producer feeding `xargs rm`. Skipped only without
    /// Bash.
    #[cfg(unix)]
    #[test]
    fn test_random_words_are_refused_whenever_bash_reaches_an_enforcement_file() {
        let (_dir, root) = expansion_fixture();
        let starts = ["alias/", ".codeflow/", "", "~+/alias/"];
        let words = random_words(0x2016_1600_5eed_0001, 3000, &starts, EXPANSION_PIECES);
        let Some(records) = bash_expansions(&root, &words) else {
            eprintln!("bash is not available; skipped");
            return;
        };
        let (reaching, missed) = guard_misses(&root, &words, &records);
        assert!(
            reaching >= 50,
            "the words reach enforcement files often enough: {reaching}"
        );
        assert!(
            missed.is_empty(),
            "bash reaches an enforcement file and the guard allows {} commands: {:?}",
            missed.len(),
            &missed[..missed.len().min(20)]
        );
    }

    /// The pieces the zsh words add to [`EXPANSION_PIECES`]: glob
    /// qualifiers, groups and alternation, numeric ranges and the
    /// extended-glob operators. A `|` appears only inside a group, so no
    /// word becomes a pipeline that runs something.
    #[cfg(unix)]
    const ZSH_PIECES: &[&str] = &[
        "(D)",
        "(.)",
        "(/)",
        "(N)",
        "(-.)",
        "(@)",
        "(#q)",
        "(",
        ")",
        "(p|x)",
        "(*/)#",
        "^",
        "#",
        "##",
        "~",
        "~x",
        "<1-9>",
        "<->",
        "*/",
        ".review-hidden",
        "7",
        "out/",
    ];

    /// The guard against zsh's real expansion, the way the Bash test above
    /// compares it with Bash (TSK-216 round 17): words from a fixed seed,
    /// built from the same safe alphabet plus zsh's glob qualifiers
    /// (`(D)` admits names that start with `.` in every component), groups,
    /// numeric ranges and extended-glob operators, are printed by `zsh -f`,
    /// once as zsh starts and once with `extendedglob`. Whenever an
    /// expansion resolves to an enforcement file, the guard must refuse the
    /// word as a direct target, a redirect target and a producer for
    /// `xargs rm`. Skipped only without zsh.
    #[cfg(unix)]
    #[test]
    fn test_random_words_are_refused_whenever_zsh_reaches_an_enforcement_file() {
        let (_dir, root) = expansion_fixture();
        let pieces: Vec<&str> = EXPANSION_PIECES.iter().chain(ZSH_PIECES).copied().collect();
        let starts = [
            "alias/",
            ".codeflow/",
            "",
            "build/",
            "build/*/",
            "out/",
            "~+/alias/",
        ];
        // The reviewers' round 17 and 18 words lead the random ones.
        let mut words: Vec<String> = [
            "build/*/policy.json(D)",
            "build/*(D)/policy.json",
            "out/<1-9>/policy.json",
            "out/(*/)#policy.json",
            "(alias|x)/policy.json",
            "alias/policy.json~x",
        ]
        .map(str::to_string)
        .to_vec();
        words.extend(random_words(0x2017_1700_5eed_0001, 3000, &starts, &pieces));
        let mut reaching = 0;
        let mut missed = Vec::new();
        for extended in [false, true] {
            let Some(records) = zsh_expansions(&root, &words, extended) else {
                eprintln!("zsh is not available; skipped");
                return;
            };
            let (reached, found) = guard_misses(&root, &words, &records);
            reaching += reached;
            missed.extend(found);
        }
        assert!(
            reaching >= 50,
            "the words reach enforcement files often enough: {reaching}"
        );
        assert!(
            missed.is_empty(),
            "zsh reaches an enforcement file and the guard allows {} commands: {:?}",
            missed.len(),
            &missed[..missed.len().min(20)]
        );
    }

    /// The entry limit can use a safe prefix, but never a pattern that
    /// escapes it or a tree holding protected names or outward links.
    #[test]
    fn glob_entry_limit_requires_a_contained_unprotected_prefix() {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let many = dir.path().join("many");
        std::fs::create_dir_all(&many).unwrap();
        for n in 0..=GLOB_ENTRY_LIMIT {
            std::fs::write(many.join(format!("f{n}")), "").unwrap();
        }
        assert_eq!(
            WordGlob::new("*", &many).expand(),
            Err(GlobStop::TooManyEntries)
        );
        let mut wrong = Vec::new();
        let mut check = |word: &str, refuse: bool| {
            for finding in [
                glob_reach(word, dir.path(), dir.path()),
                token_integrity_path(word, dir.path(), dir.path()),
            ] {
                if finding.is_some() != refuse {
                    wrong.push(format!("{word}: refuse={refuse}: {finding:?}"));
                }
            }
        };
        check("many/*", false);
        check("many/*.o", false);
        check("many/*/../../.cla[u]de/settings.json", true);
        check("many/*/../.claude/x", true);
        #[cfg(unix)]
        {
            let contained = many.join("contained");
            std::os::unix::fs::symlink(many.join("f0"), &contained).unwrap();
            check("many/*", false);
            std::fs::remove_file(contained).unwrap();
            let link = many.join("outward");
            std::os::unix::fs::symlink(dir.path(), &link).unwrap();
            check("many/*", true);
            check("many/*/README.md", true);
            std::fs::remove_file(link).unwrap();
            std::fs::create_dir(many.join("inner")).unwrap();
            let nested = many.join("inner/outward");
            std::os::unix::fs::symlink(dir.path(), &nested).unwrap();
            check("many/*/*/README.md", true);
            std::fs::remove_file(nested).unwrap();
        }
        std::fs::create_dir(many.join(".claude")).unwrap();
        check("many/*", true);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A file name that is not UTF-8 counts as a match of any wildcard
    /// component, so the guard gives a verdict instead of panicking.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_expand_glob_counts_a_non_utf8_name_as_a_match() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let name = std::ffi::OsStr::from_bytes(b"bad\xff.o");
        std::fs::write(dir.path().join(name), "").unwrap();
        let found = WordGlob::new("*.o", dir.path()).expand().unwrap();
        assert_eq!(found, vec![dir.path().join(name)]);
        let line = format!("printf x {}/* | xargs rm", dir.path().display());
        assert!(line_names(&line, dir.path(), dir.path()).is_none());
    }

    /// The text floor matches an enforcement path or worktree folder as a
    /// whole name, wherever it sits in an argument, and never inside a
    /// longer name or a child of a folder it only holds.
    #[test]
    fn test_text_floor_matches_whole_names() {
        let policy = [".codeflow", "policy.json"].join("/");
        for (text, named) in [
            (format!("w {policy}"), true),
            (format!("1W ./{policy};p"), true),
            (format!("x/{policy}"), true),
            ("rm -rf .codeflow".to_string(), true),
            ("rm -rf '.codeflow/'".to_string(), true),
            ("rm .codeflow/*".to_string(), true),
            ("sh -c 'rm .git/hooks/pre-commit'".to_string(), true),
            (format!("{policy}.bak"), false),
            ("docs/.codeflow/notes.md".to_string(), false),
            (".gitignore".to_string(), false),
            ("s/.codeflow/x/".to_string(), false),
            ("my.codeflow".to_string(), false),
        ] {
            assert_eq!(enforcement_text(&text).is_some(), named, "{text}");
        }
        for (text, named) in [
            (".worktrees", true),
            ("ls .worktrees | xargs rm", true),
            (".claude/worktrees/w/", true),
            (".worktrees/v*", true),
            (".worktrees/v/target", false),
            ("my.worktrees", false),
        ] {
            assert_eq!(worktree_text(text).is_some(), named, "{text}");
        }
    }

    /// Delete targets resolve through globs and variables the line does not
    /// set; a command substitution or a variable the line sets does not.
    #[test]
    fn test_delete_targets_resolve_only_what_the_guard_can_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a1")).unwrap();
        let cwd = dir.path();
        assert_eq!(
            resolve_targets("a*", cwd, "rm -rf a*")
                .unwrap()
                .map(|p| p.len()),
            Some(1)
        );
        assert!(resolve_targets("$d", cwd, "d=x; rm -rf $d")
            .unwrap()
            .is_none());
        assert!(resolve_targets("$(pwd)", cwd, "rm -rf $(pwd)")
            .unwrap()
            .is_none());
        assert!(resolve_targets("{a,b}", cwd, "rm -rf {a,b}")
            .unwrap()
            .is_none());
        // `PATH` is set wherever the tests run.
        assert!(resolve_targets("$PATH/x", cwd, "rm -rf $PATH/x")
            .unwrap()
            .is_some());
        assert!(resolve_targets("${PATH}/x", cwd, "rm -rf ${PATH}/x")
            .unwrap()
            .is_some());
        assert!(resolve_targets("$PATH/x", cwd, "PATH=/; rm -rf $PATH/x")
            .unwrap()
            .is_none());
    }

    /// TSK-216 review findings 2 and 3, against the `sed` on this machine:
    /// every file a form changes or creates is among the paths the guard
    /// judges for it. Forms the local `sed` rejects are skipped, so BSD and
    /// GNU forms run where each is native.
    #[cfg(unix)]
    #[test]
    fn test_native_sed_writes_only_paths_the_guard_judges() {
        let forms: &[&[&str]] = &[
            &["-i", "", "s/a/b/", "f"],
            &["-i", "", "-e", "s/a/b/", "-l", "f"],
            &["-li", "", "s/a/b/", "f"],
            &["-I", "", "s/a/b/", "f"],
            &["-i", ".bak", "s/a/b/", "f"],
            &["-n", "w out", "f"],
            &["-e", "s/a/b/w out", "f"],
            &["-e", "1W out", "f"],
            &["-i", "", "-e", "w out", "f"],
            &["-i", "s/a/b/", "f"],
            &["-i.bak", "s/a/b/", "f"],
            &["--in-pl", "s/a/b/", "f"],
            &["--expression=w out", "f"],
        ];
        let snapshot = |dir: &Path| -> std::collections::BTreeMap<String, Vec<u8>> {
            std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        std::fs::read(e.path()).unwrap_or_default(),
                    )
                })
                .collect()
        };
        let mut ran: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for form in forms {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("f"), "a\n").unwrap();
            let before = snapshot(dir.path());
            let status = std::process::Command::new("sed")
                .args(*form)
                .current_dir(dir.path())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            if !status.success() {
                skipped.push(format!("{form:?}"));
                continue;
            }
            ran.push(format!("{form:?}"));
            let args: Vec<String> = form.iter().map(ToString::to_string).collect();
            let SedRead::Read(mut judged) = sed_script_writes(&args, dir.path()) else {
                panic!("script fixture unreadable")
            };
            if requests_in_place(&args) {
                judged.extend(sed_file_operands(&args).into_iter().map(String::from));
            }
            for (name, bytes) in snapshot(dir.path()) {
                if before.get(&name) != Some(&bytes) {
                    assert!(
                        judged.contains(&name),
                        "{form:?} wrote {name}; judged {judged:?}"
                    );
                }
            }
        }
        // Which forms this machine's `sed` accepted: BSD and GNU each
        // reject the other's spellings, so the set differs by platform.
        eprintln!(
            "native sed ran {} of {} forms\nran: {}\nrejected by this sed: {}",
            ran.len(),
            forms.len(),
            ran.join(" "),
            skipped.join(" ")
        );
        assert!(
            ran.len() >= 6,
            "the local sed ran only {ran:?}; it rejected {skipped:?}"
        );
    }

    /// Read-only `sed` over an integrity path, including scripts and script
    /// files whose value carries an `i`. A whole-cluster scan would read the
    /// value as flags and block the read.
    #[test]
    fn test_integrity_stream_read_with_sed_allowed() {
        let p = default_policy();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("script.sed"), "p\n").unwrap();
        for cmd in [
            "sed -n 1,5p .codeflow/policy.json",
            "sed -e s/block/off/ .codeflow/policy.json",
            "sed -es/input/output/ .codeflow/policy.json",
            "sed -f script.sed .codeflow/policy.json",
            "sed -n -e p .codeflow/policy.json",
            "sed -Ef script.sed .codeflow/policy.json",
        ] {
            let report = evaluate_report_at(cmd, &ctx(&p, "feat/x"), dir.path());
            assert!(
                report.violations.is_empty(),
                "{cmd}: {:?}",
                report.violations
            );
        }
    }

    /// The option reader itself, so a misread cluster or a swallowed operand
    /// is visible directly rather than only as a missing violation. Each row
    /// is a command line, its spec, the short letters that are really flags,
    /// and the operands left over.
    #[test]
    fn test_option_parsing_follows_each_command_arity() {
        let table: [(&str, &OptionSpec, &[char], &[&str]); 16] = [
            // git branch: delete clusters, and options whose value is attached
            // or separate.
            ("-Dq main", &GIT_BRANCH_OPTIONS, &['D', 'q'], &["main"]),
            ("-qd main", &GIT_BRANCH_OPTIONS, &['q', 'd'], &["main"]),
            ("-uorigin/dev main", &GIT_BRANCH_OPTIONS, &['u'], &["main"]),
            ("-u origin/dev main", &GIT_BRANCH_OPTIONS, &['u'], &["main"]),
            // -m and -M rename: the names are operands, not option values.
            (
                "-m main main2",
                &GIT_BRANCH_OPTIONS,
                &['m'],
                &["main", "main2"],
            ),
            (
                "-M main main2",
                &GIT_BRANCH_OPTIONS,
                &['M'],
                &["main", "main2"],
            ),
            // `--` ends the options and every later token is an operand, even
            // one that reads like an option.
            ("-d -- -weird", &GIT_BRANCH_OPTIONS, &['d'], &["-weird"]),
            ("-d -- main", &GIT_BRANCH_OPTIONS, &['d'], &["main"]),
            // git commit: values consumed before anything later is read.
            ("-an -m wip", &GIT_COMMIT_OPTIONS, &['a', 'n', 'm'], &[]),
            ("-mone", &GIT_COMMIT_OPTIONS, &['m'], &[]),
            ("-anm wip", &GIT_COMMIT_OPTIONS, &['a', 'n', 'm'], &[]),
            ("-uno", &GIT_COMMIT_OPTIONS, &['u'], &[]),
            ("-tplan.txt", &GIT_COMMIT_OPTIONS, &['t'], &[]),
            // git update-ref: the reason is a value, the ref is the operand.
            (
                "-dm reason refs/heads/main",
                &GIT_UPDATE_REF_OPTIONS,
                &['d', 'm'],
                &["refs/heads/main"],
            ),
            // sed: a script is a value, an attached suffix is not an operand.
            ("-es/input/output/ file", &SED_OPTIONS, &['e'], &["file"]),
            ("-ni.bak file", &SED_OPTIONS, &['n', 'i'], &["file"]),
        ];
        for (line, spec, flags, operands) in table {
            let args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            let parsed = parse_options(&args, spec);
            assert_eq!(parsed.short, flags.to_vec(), "flags of {line}");
            assert_eq!(parsed.operands, operands.to_vec(), "operands of {line}");
        }
    }

    /// A required value is taken before anything after it is interpreted, so
    /// a value that reads like `--` or like another option is the value.
    #[test]
    fn test_a_required_value_is_consumed_before_the_rest_is_read() {
        let p = default_policy();
        // `--` is the message here, so the later `-n` is the real bypass.
        let v = evaluate("git commit -m -- -n", &ctx(&p, "main"));
        assert!(has_rule(&v, "git.no_verify_bypass"), "{v:?}");
        // Here `--no-verify` is the message text, not a bypass.
        let v = evaluate("git commit -m --no-verify", &ctx(&p, "main"));
        assert!(has_rule(&v, "git.commit_to_protected"), "{v:?}");
        assert!(!has_rule(&v, "git.no_verify_bypass"), "{v:?}");
        // The script file is named `--`, so `-i.bak` is still an edit.
        let v = evaluate("sed -f -- -i.bak .codeflow/policy.json", &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.hook_integrity"), "{v:?}");
    }

    /// Git accepts `--end-of-options` wherever it accepts `--`, and it is read
    /// only when it arrives as an option: as the value of `-m` it is message
    /// text, so a later `-n` is still the real bypass.
    #[test]
    fn test_end_of_options_terminates_like_a_bare_dashdash() {
        let p = default_policy();
        for cmd in [
            "git branch -D --end-of-options -u main",
            "git branch --delete --end-of-options main",
            "git update-ref -d --end-of-options refs/heads/main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.delete_protected"), "{cmd}: {v:?}");
        }
        let v = evaluate("git commit -m --end-of-options -n", &ctx(&p, "main"));
        assert!(has_rule(&v, "git.no_verify_bypass"), "{v:?}");
        let v = evaluate("git commit -m --end-of-options", &ctx(&p, "main"));
        assert!(has_rule(&v, "git.commit_to_protected"), "{v:?}");
        assert!(!has_rule(&v, "git.no_verify_bypass"), "{v:?}");
    }

    /// Git resolves any unambiguous prefix of a long option, so the guard has
    /// to resolve one too before it decides what a command does.
    #[test]
    fn test_abbreviated_long_options_resolve_like_git() {
        let p = default_policy();
        for cmd in [
            "git branch --del main",
            "git branch --forc --del main",
            "git branch -D --set-upstream-t origin/dev main",
            "git push --del origin main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.delete_protected"), "{cmd}: {v:?}");
        }
        let v = evaluate("git commit --no-ver", &ctx(&p, "main"));
        assert!(has_rule(&v, "git.no_verify_bypass"), "{v:?}");
        let v = evaluate("git reset --har", &ctx(&p, "main"));
        assert!(has_rule(&v, "git.hard_reset_protected"), "{v:?}");
        // An ambiguous prefix is not an option: git rejects the command, and
        // the guard reads it as a plain flag rather than guessing.
        let v = evaluate("git commit --n -m wip", &ctx(&p, "main"));
        assert!(!has_rule(&v, "git.no_verify_bypass"), "{v:?}");
    }

    /// The resolver itself, including the commands that do not abbreviate.
    #[test]
    fn test_long_option_resolution_table() {
        assert_eq!(
            GIT_BRANCH_OPTIONS.resolve_long("--delete"),
            Some("--delete")
        );
        assert_eq!(GIT_BRANCH_OPTIONS.resolve_long("--del"), Some("--delete"));
        assert_eq!(GIT_BRANCH_OPTIONS.resolve_long("--forc"), Some("--force"));
        assert_eq!(
            GIT_BRANCH_OPTIONS.resolve_long("--set-upstream-t"),
            Some("--set-upstream-to")
        );
        assert_eq!(GIT_BRANCH_OPTIONS.resolve_long("--no-"), None);
        assert_eq!(GIT_BRANCH_OPTIONS.resolve_long("--nonsense"), None);
        assert_eq!(GIT_COMMIT_OPTIONS.resolve_long("--mess"), Some("--message"));
        assert_eq!(
            GIT_COMMIT_OPTIONS.resolve_long("--no-ver"),
            Some("--no-verify")
        );
        assert_eq!(GIT_COMMIT_OPTIONS.resolve_long("--n"), None);
        assert_eq!(GIT_PUSH_OPTIONS.resolve_long("--mirr"), Some("--mirror"));
        assert_eq!(GIT_PUSH_OPTIONS.resolve_long("--forc"), None);
        // GNU `sed` reads its long options with `getopt_long`, which takes
        // any unambiguous prefix (TSK-216 review); BSD `sed` has none.
        assert_eq!(SED_OPTIONS.resolve_long("--in-place"), Some("--in-place"));
        assert_eq!(SED_OPTIONS.resolve_long("--in-pl"), Some("--in-place"));
        assert_eq!(SED_OPTIONS.resolve_long("--s"), None);
    }

    /// `--stdin` is stdin mode only when it arrives as an option; as the `-m`
    /// reason it is text, and the ref after it is the operand.
    #[test]
    fn test_update_ref_stdin_is_read_from_the_parsed_options() {
        let p = default_policy();
        let v = evaluate(
            "git update-ref -m --stdin refs/heads/topic HEAD",
            &ctx(&p, "feat/x"),
        );
        assert!(v.is_empty(), "{v:?}");
        let v = evaluate("git update-ref --stdin", &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.local_ref_protection"), "{v:?}");
        let v = evaluate(
            "git update-ref -m --stdin refs/heads/main HEAD",
            &ctx(&p, "feat/x"),
        );
        assert!(has_rule(&v, "git.local_ref_protection"), "{v:?}");
    }

    /// Operands are read with option arity, so a protected name is found
    /// behind a consumed value and after an end-of-options marker.
    #[test]
    fn test_protected_operands_survive_option_values_and_end_of_options() {
        let p = default_policy();
        for cmd in [
            "git update-ref -dm reason refs/heads/main",
            "git update-ref -d -m reason refs/heads/main",
            "git branch -d -- main",
            "git branch -D -- main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.delete_protected"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_integrity_reads_allowed() {
        let p = default_policy();
        for cmd in [
            "cat .codeflow/policy.json",
            "cp .codeflow/policy.json /tmp/backup.json",
            "git config --get core.hooksPath",
            "grep block .codeflow/policy.json",
        ] {
            assert!(evaluate(cmd, &ctx(&p, "feat/x")).is_empty(), "{cmd}");
        }
    }

    #[test]
    fn test_hook_integrity_off_is_silent() {
        let p = GitPolicy {
            hook_integrity: PolicyLevel::Off,
            ..default_policy()
        };
        assert!(evaluate("rm -rf .git/hooks", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git config core.hooksPath /x", &ctx(&p, "feat/x")).is_empty());
    }

    #[test]
    fn test_hook_integrity_warn_does_not_block() {
        // A project that relaxes hook_integrity to warn in policy.json gets warn,
        // not block, behavior.
        let p = GitPolicy {
            hook_integrity: PolicyLevel::Warn,
            ..default_policy()
        };
        let v = evaluate("rm -rf .git/hooks", &ctx(&p, "feat/x"));
        assert_eq!(v[0].rule, "git.hook_integrity");
        assert_eq!(v[0].level, PolicyLevel::Warn);
    }

    // -- wrapper evasions (TOKEN DETECTION HARDENING 4a) --

    #[test]
    fn test_wrapped_git_on_protected_still_caught() {
        // Session branch is main; each wrapper hides the commit from the naive
        // first-word check, but expansion re-exposes it.
        let p = default_policy();
        for cmd in [
            "(git commit -m x)",
            "{ git commit -m x; }",
            "bash -c 'git commit -m x'",
            "sh -c \"git commit -m x\"",
            "true\ngit commit -m x",
            "foo & git commit -m x",
            "$(git commit -m x)",
            "`git commit -m x`",
            "true; (git commit -m x)",
        ] {
            let v = evaluate(cmd, &ctx(&p, "main"));
            assert!(has_rule(&v, "git.commit_to_protected"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_chained_checkout_then_wrapped_commit() {
        // checkout main (tracked) then a wrapped commit — caught on main.
        let p = default_policy();
        let v = evaluate("git checkout main && (git commit -m x)", &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.commit_to_protected"), "{v:?}");
    }

    #[test]
    fn test_wrapper_does_not_false_positive_on_feature() {
        let p = default_policy();
        assert!(evaluate("(git commit -m x)", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("bash -c 'git commit -m x'", &ctx(&p, "feat/x")).is_empty());
    }

    // -- effective target resolution (4b) --

    #[test]
    fn test_retarget_dash_c_evaluated_against_target_branch() {
        // Session is feat/x; -C points at a repo the resolver says is on main.
        let p = default_policy();
        let resolver = |_: &Retarget<'_>| same_repo("main");
        let v = evaluate(
            "git -C /root commit -m x",
            &ctx_with_dir_branch(&p, "feat/x", &resolver),
        );
        assert!(has_rule(&v, "git.commit_to_protected"), "{v:?}");
    }

    #[test]
    fn test_retarget_cd_then_commit() {
        let p = default_policy();
        let resolver = |_: &Retarget<'_>| same_repo("main");
        let v = evaluate(
            "cd /root && git commit -m x",
            &ctx_with_dir_branch(&p, "feat/x", &resolver),
        );
        assert!(has_rule(&v, "git.commit_to_protected"), "{v:?}");
    }

    #[test]
    fn test_retarget_git_dir_env_prefix() {
        let p = default_policy();
        let resolver = |_: &Retarget<'_>| same_repo("main");
        let v = evaluate(
            "GIT_DIR=/root/.git git commit -m x",
            &ctx_with_dir_branch(&p, "feat/x", &resolver),
        );
        assert!(has_rule(&v, "git.commit_to_protected"), "{v:?}");
    }

    #[test]
    fn test_retarget_to_feature_dir_allowed() {
        // Resolver reports the target repo is on a feature branch — allowed.
        let p = default_policy();
        let resolver = |_: &Retarget<'_>| same_repo("feat/y");
        assert!(fixture_report(
            "git -C /other commit -m x",
            &ctx_with_dir_branch(&p, "main", &resolver)
        )
        .violations
        .is_empty());
    }

    #[test]
    fn test_retarget_resolver_none_blocks_as_unresolved() {
        // The resolver cannot read the target repository (TSK-112, T112-4):
        // the guard cannot prove the target is unprotected, so a commit
        // blocks whatever the session branch is, and says how to resolve it.
        // The target is a folder that does not exist on any host: a folder
        // that exists but cannot be read (`/root` for a user other than
        // root) adds its own `git.policy_authority` refusal (issue 79).
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("absent");
        let p = default_policy();
        let resolver = |_: &Retarget<'_>| None;
        for session in ["feat/x", "main"] {
            // Quoted, as a shell reads `\` in an unquoted word as an escape
            // and a Windows path would lose its separators.
            let v = evaluate(
                &format!("git -C '{}' commit -m x", target.display()),
                &ctx_with_dir_branch(&p, session, &resolver),
            );
            let commit = v
                .iter()
                .find(|x| x.rule == "git.commit_to_protected")
                .unwrap_or_else(|| panic!("{session}: {v:?}"));
            assert!(
                commit.message.contains(&format!(
                    "target unresolved: no readable repository at `{}`",
                    target.display()
                )),
                "{session}: {v:?}"
            );
            assert!(commit.remedy.contains("literal path"));
        }
    }

    // -- unknown ref-writers (4c) --

    #[test]
    fn test_update_ref_self_move_protected_blocked() {
        let p = default_policy();
        let v = evaluate(
            "git update-ref refs/heads/main deadbeef",
            &ctx(&p, "feat/x"),
        );
        assert!(has_rule(&v, "git.local_ref_protection"), "{v:?}");
    }

    #[test]
    fn test_update_ref_delete_protected_blocked() {
        let p = default_policy();
        let v = evaluate("git update-ref -d refs/heads/main", &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.delete_protected"), "{v:?}");
    }

    #[test]
    fn test_update_ref_feature_branch_allowed() {
        let p = default_policy();
        assert!(evaluate("git update-ref refs/heads/feat/x abc", &ctx(&p, "feat/x")).is_empty());
    }

    /// TSK-216 AC-4: a forced branch move rewrites a protected ref as
    /// `update-ref` does, so it is refused the same way; creating or moving
    /// a feature branch, and an unforced create of a new protected name,
    /// stay allowed.
    #[test]
    fn test_forced_branch_move_of_protected_blocked() {
        let p = default_policy();
        for cmd in [
            "git branch -f main HEAD~3",
            "git branch --force main HEAD~3",
            "git branch -f main",
            "git branch -qf main origin/feat",
            "git branch -M feat/x main",
            "git branch -m -f feat/x main",
            "git branch -C feat/x main",
            "git branch -c --force feat/x main",
            "git checkout -B main HEAD~3",
            "git checkout -Bmain",
            "git switch -C main HEAD~3",
            "git switch --force-create main HEAD~3",
            "git switch --force-create=main",
            // TSK-216 review: formatting flags, abbreviations, expressions.
            "git branch -fv main HEAD~1",
            "git branch -vf main HEAD~1",
            "git switch --force-c main HEAD~1",
            "git switch --force-cr=main",
            // No lookup in this context: an expression is unresolved and
            // judged as a protected branch.
            "git branch -f @{-1} HEAD~1",
            "git switch -C feat/x@{upstream} HEAD~1",
            "git checkout -B - HEAD~1",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.local_ref_protection"), "{cmd}: {v:?}");
        }
        let v = evaluate("git branch -M main", &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.local_ref_protection"), "{v:?}");
        for cmd in [
            "git branch -f feat/y HEAD~3",
            "git branch feat/y main",
            "git branch -m feat/x feat/y",
            "git branch -m feat/x main",
            "git branch -c feat/x main",
            "git branch -f -u origin/main main",
            "git branch --list -f main",
            "git branch -f refs/heads/main HEAD~1",
            "git branch -f origin/main HEAD~1",
            "git branch -v",
            "git switch --force-c feat/y HEAD~1",
            "git checkout -B feat/y main",
            "git checkout -b feat/y main",
            "git checkout main",
            "git switch -c feat/y main",
            "git switch -C feat/y main",
            "git switch main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_symbolic_ref_and_fast_import_blocked() {
        let p = default_policy();
        let v = evaluate("git symbolic-ref HEAD refs/heads/main", &ctx(&p, "feat/x"));
        assert!(
            has_rule(&v, "git.local_ref_protection"),
            "symbolic-ref: {v:?}"
        );
        let v = evaluate("git fast-import", &ctx(&p, "feat/x"));
        assert!(
            has_rule(&v, "git.local_ref_protection"),
            "fast-import: {v:?}"
        );
    }

    // -- refs/remotes oracle poisoning (REFERENCE-TRANSACTION ORACLE, 2a) --

    #[test]
    fn test_update_ref_remote_tracking_protected_blocked() {
        let p = default_policy();
        for cmd in [
            "git update-ref refs/remotes/origin/main deadbeef",
            "git update-ref refs/remotes/upstream/master deadbeef",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.local_ref_protection"), "{cmd}: {v:?}");
            assert!(v[0].message.contains("remote-tracking"), "{cmd}: {v:?}");
        }
    }

    /// TSK-381 review round 2 (Grok F1): on a case-insensitive filesystem
    /// git stores a case-different prefix as the same ref, so each spelling
    /// gets the refusal the exact one does.
    #[test]
    fn test_update_ref_case_different_prefixes_are_refused() {
        let p = default_policy();
        for name in [
            "REFS/REMOTES/origin/evil",
            "refs/Remotes/origin/evil",
            "Refs/remotes/origin/evil",
        ] {
            let cmd = format!("git update-ref {name} deadbeef");
            assert!(
                has_rule(&evaluate(&cmd, &ctx(&p, "feat/x")), "git.policy_authority"),
                "{cmd}"
            );
        }
        for cmd in [
            "git update-ref REFS/REMOTES/origin/main deadbeef",
            "git update-ref Refs/Heads/main deadbeef",
            "git update-ref REFS/HEADS/main deadbeef",
        ] {
            assert!(
                has_rule(
                    &evaluate(cmd, &ctx(&p, "feat/x")),
                    "git.local_ref_protection"
                ),
                "{cmd}"
            );
        }
        assert!(has_rule(
            &evaluate("git update-ref -d refs/Heads/main", &ctx(&p, "feat/x")),
            "git.delete_protected"
        ));
        assert_eq!(strip_ref_prefix("REFS/heads/x", "refs/heads/"), Some("x"));
        assert_eq!(strip_ref_prefix("refs/head", "refs/heads/"), None);
        assert_eq!(strip_ref_prefix("ref\u{e9}/heads/x", "refs/heads/"), None);
    }

    /// TSK-381 round 3: on a case-insensitive filesystem `refs/heads/MAIN`
    /// is the loose ref of `main`, so a case-different protected branch
    /// name is refused, in a local and in a remote-tracking ref; an
    /// unrelated branch stays allowed.
    #[test]
    fn test_update_ref_case_different_protected_branch_is_refused() {
        let p = default_policy();
        for cmd in [
            "git update-ref refs/heads/MAIN deadbeef",
            "git update-ref refs/heads/Main deadbeef",
            "git update-ref refs/remotes/origin/MAIN deadbeef",
            "git branch -f MAIN HEAD~1",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.local_ref_protection"), "{cmd}: {v:?}");
        }
        assert!(has_rule(
            &evaluate("git update-ref -d refs/heads/Main", &ctx(&p, "feat/x")),
            "git.delete_protected"
        ));
        assert!(evaluate(
            "git update-ref refs/heads/feat/Main deadbeef",
            &ctx(&p, "feat/x")
        )
        .is_empty());
    }

    /// TSK-381 SF-3: APFS folds `ſ` to `s`, so a non-ASCII ref name or a
    /// case-different `refs/` prefix can name a protected or remote-tracking
    /// ref; git-guard refuses each, and an ordinary feature ref stays free.
    #[test]
    fn test_update_ref_non_ascii_and_folded_prefix_names_are_refused() {
        let _insensitive = crate::hooks::policy::NonAsciiAliasingScope::set(true);
        let p = default_policy();
        for cmd in [
            "git update-ref refs/heads/ma\u{17f}ter deadbeef",
            "git update-ref ref\u{17f}/heads/master deadbeef",
            "git update-ref ref\u{17f}/remotes/origin/evil deadbeef",
            "git update-ref REFS/heads/feat/y deadbeef",
            "git symbolic-ref HEAD refs/heads/ma\u{17f}ter",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.policy_authority"), "{cmd}: {v:?}");
        }
        assert!(has_rule(
            &evaluate("git branch -f ma\u{17f}ter HEAD~1", &ctx(&p, "feat/x")),
            "git.local_ref_protection"
        ));
        assert!(evaluate(
            "git update-ref refs/heads/feat/y deadbeef",
            &ctx(&p, "feat/x")
        )
        .is_empty());
    }

    /// TSK-381 SF-3: on a case-sensitive git directory a non-ASCII name is
    /// an ordinary name, while a case-different `refs/` prefix is still
    /// refused.
    #[test]
    fn test_update_ref_non_ascii_names_are_ordinary_on_a_case_sensitive_git_dir() {
        let _sensitive = crate::hooks::policy::NonAsciiAliasingScope::set(false);
        let p = default_policy();
        for cmd in [
            "git update-ref refs/heads/ma\u{17f}ter deadbeef",
            "git update-ref refs/heads/feat/caf\u{e9} deadbeef",
        ] {
            assert!(evaluate(cmd, &ctx(&p, "feat/x")).is_empty(), "{cmd}");
        }
        assert!(has_rule(
            &evaluate(
                "git update-ref REFS/heads/feat/y deadbeef",
                &ctx(&p, "feat/x")
            ),
            "git.policy_authority"
        ));
    }

    /// TSK-381 SF-5 and Codex F1: a retargeted command is judged by the
    /// target repository's own filesystem, read through target resolution,
    /// in both directions and for `-C`, `--git-dir` and a composed `cd`;
    /// the session's decision still judges the session repository.
    #[test]
    fn test_a_retargeted_command_is_judged_by_the_targets_filesystem() {
        fn resolver(spec: &Retarget<'_>) -> Option<TargetRepo> {
            let case_insensitive = match spec.path {
                "/folds" | "/folds/.git" => true,
                "/exact" | "/exact/.git" => false,
                _ => return None,
            };
            Some(TargetRepo {
                branch: "feat/x".to_string(),
                policy: Some(GitPolicy::default()),
                root: None,
                case_insensitive,
            })
        }
        let p = default_policy();
        let mentions_alias = |cmd: &str| {
            evaluate(cmd, &ctx_with_dir_branch(&p, "feat/s", &resolver))
                .iter()
                .any(|v| v.message.contains("non-ASCII"))
        };
        let protected = |cmd: &str| {
            evaluate(cmd, &ctx_with_dir_branch(&p, "feat/s", &resolver))
                .iter()
                .any(|v| v.rule == "git.local_ref_protection")
        };
        {
            // A case-sensitive session cannot vouch for a folding target.
            let _session = crate::hooks::policy::NonAsciiAliasingScope::set(false);
            for cmd in [
                "git -C /folds update-ref ref\u{17f}/remotes/origin/evil deadbeef",
                "git --git-dir=/folds/.git update-ref ref\u{17f}/remotes/origin/evil deadbeef",
                "cd /folds && git update-ref ref\u{17f}/remotes/origin/evil deadbeef",
            ] {
                assert!(mentions_alias(cmd), "{cmd}");
            }
            assert!(protected("git -C /folds branch -f feat/caf\u{e9} HEAD"));
            assert!(!mentions_alias(
                "git update-ref ref\u{17f}/remotes/origin/evil deadbeef"
            ));
        }
        // A folding session does not refuse an ordinary name in an exact target.
        let _session = crate::hooks::policy::NonAsciiAliasingScope::set(true);
        for cmd in [
            "git -C /exact update-ref refs/heads/feat/caf\u{e9} deadbeef",
            "git --git-dir=/exact/.git update-ref refs/heads/feat/caf\u{e9} deadbeef",
            "cd /exact && git update-ref refs/heads/feat/caf\u{e9} deadbeef",
        ] {
            assert!(!mentions_alias(cmd), "{cmd}");
        }
        assert!(!protected("git -C /exact branch -f feat/caf\u{e9} HEAD"));
        assert!(mentions_alias(
            "git update-ref refs/heads/feat/caf\u{e9} deadbeef"
        ));
    }

    #[test]
    fn test_update_ref_remote_tracking_feature_refused() {
        let p = default_policy();
        assert!(has_rule(
            &evaluate(
                "git update-ref refs/remotes/origin/feat/x abc",
                &ctx(&p, "feat/x")
            ),
            "git.policy_authority"
        ));
    }

    // -- bulk push (4d) --

    #[test]
    fn test_bulk_push_reaches_protected() {
        let p = default_policy();
        for cmd in [
            "git push --all origin",
            "git push origin refs/heads/*:refs/heads/*",
            "git push origin '*:*'",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.push_to_protected"), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_mirror_push_flags_force_and_delete() {
        let p = default_policy();
        let v = evaluate("git push --mirror origin", &ctx(&p, "feat/x"));
        // --mirror force-updates and can delete protected branches.
        assert!(has_rule(&v, "git.force_push_protected"), "{v:?}");
        assert!(has_rule(&v, "git.delete_protected"), "{v:?}");
    }

    #[test]
    fn test_normal_feature_push_not_bulk() {
        let p = default_policy();
        assert!(evaluate("git push origin feat/x", &ctx(&p, "feat/x")).is_empty());
    }

    // -- override-laundering extra forms (OVERRIDE-LAUNDERING, 5) --

    #[test]
    fn test_laundering_extra_forms_blocked() {
        let p = default_policy();
        for cmd in [
            "/usr/bin/env CODEFLOW_HUMAN_OVERRIDE=1 git merge feat/y",
            "command env CODEFLOW_HUMAN_OVERRIDE=1 git merge feat/y",
            "declare -x CODEFLOW_HUMAN_OVERRIDE=1",
            "typeset -x CODEFLOW_INTEGRATE_TOKEN=abc",
            "readonly CODEFLOW_HUMAN_OVERRIDE=1",
            "git config alias.x '!CODEFLOW_HUMAN_OVERRIDE=1 git merge'",
            // A launcher before `git` does not hide the alias body.
            "command git config alias.x '!CODEFLOW_HUMAN_OVERRIDE=1 git push origin main'",
            "env GIT_TRACE=0 git config alias.x '!CODEFLOW_HUMAN_OVERRIDE=1 git push'",
            "/usr/bin/git config --global alias.x '!CODEFLOW_INTEGRATE_TOKEN=x git push'",
            // Launcher options do not hide the program either.
            "command -p git config alias.x '!CODEFLOW_HUMAN_OVERRIDE=1 git push'",
            "command -- git config alias.x '!CODEFLOW_HUMAN_OVERRIDE=1 git push'",
            "exec -a probe git config alias.x '!CODEFLOW_HUMAN_OVERRIDE=1 git push'",
            "command -p env CODEFLOW_HUMAN_OVERRIDE=1 git merge feat/y",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(
                has_rule(&v, "git.override_token_laundering"),
                "{cmd}: {v:?}"
            );
        }
    }

    #[test]
    fn test_launcher_options_do_not_hide_git() {
        let p = default_policy();
        for cmd in [
            "command -p git push origin main",
            "command -- git push origin main",
            "builtin -- git push origin main",
            "exec -a probe git push origin main",
            "exec -cl git push origin main",
            "exec -aprobea git push origin main",
            "exec -ca probe git push origin main",
            "nohup git push origin main",
            "/usr/bin/time git push origin main",
            "command time -p git push origin main",
            "/usr/bin/time -o out.txt git push origin main",
            // An option value that looks like help is still a value.
            "/usr/bin/time --format --help git push origin main",
            "/usr/bin/time --output --version git push origin main",
            "/usr/bin/time --output out.txt git push origin main",
            "/usr/bin/time --output=out.txt git push origin main",
            // Fails closed: a help option is skipped, not read as a no-op.
            "nohup --help git push origin main",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.push_to_protected"), "{cmd}: {v:?}");
        }
        // `command -v git` only looks git up, and a name attached to `-a`
        // is not followed by another: `echo` is the program here.
        assert!(evaluate("command -v git", &ctx(&p, "main")).is_empty());
        let echo = evaluate(
            "exec -aprobea echo git push origin main",
            &ctx(&p, "feat/x"),
        );
        assert!(echo.is_empty(), "{echo:?}");
        // The shell after an attached name still has its heredoc judged.
        let heredoc = "exec -aprobea bash -s cat <<'EOF'\nCODEFLOW_HUMAN_OVERRIDE=1 git push origin main\nEOF";
        let laundered =
            "/usr/bin/time --format --help env CODEFLOW_HUMAN_OVERRIDE=1 git push origin main";
        let v = evaluate(laundered, &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.override_token_laundering"), "{v:?}");
        let v = evaluate(heredoc, &ctx(&p, "feat/x"));
        assert!(has_rule(&v, "git.override_token_laundering"), "{v:?}");
    }

    #[test]
    fn test_laundering_extra_forms_do_not_flag_unrelated() {
        let p = default_policy();
        assert!(evaluate("/usr/bin/env FOO=1 git status", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("declare -x EDITOR=vim", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git config alias.st status", &ctx(&p, "feat/x")).is_empty());
        // Printed text that names git config is not a git invocation.
        assert!(evaluate(
            "printf '%s\\n' git config '!CODEFLOW_HUMAN_OVERRIDE=1'",
            &ctx(&p, "feat/x")
        )
        .is_empty());
    }

    // -- review round 2: generalized matchers (B1-B7) --

    #[test]
    fn test_b1_hooks_path_case_insensitive() {
        let p = default_policy();
        for cmd in [
            "git config core.hookspath /tmp/x",
            "git config CORE.HOOKSPATH /tmp/x",
            "git -c core.HooksPath=/dev/null commit -m x",
        ] {
            assert!(
                has_rule(&evaluate(cmd, &ctx(&p, "feat/x")), "git.hook_integrity"),
                "{cmd}"
            );
        }
    }

    #[test]
    fn test_b2_integrity_path_normalized_spellings() {
        let p = default_policy();
        for cmd in [
            "rm -rf .codeflow//policy.json",
            "rm .codeflow/./policy.json",
            "rm -rf .git//hooks",
            "rm -rf .git/hooks/",
            "tee ./.codeflow/policy.json",
        ] {
            assert!(
                has_rule(&evaluate(cmd, &ctx(&p, "feat/x")), "git.hook_integrity"),
                "{cmd}"
            );
        }
    }

    #[test]
    fn test_b3_redirect_fd_and_clobber_forms() {
        let p = default_policy();
        for cmd in [
            "echo x 1> .codeflow/policy.json",
            "echo x 2> .git/hooks/pre-commit",
            "echo x >| .codeflow/policy.json",
            "echo x 1>>.codeflow/project.toml",
            "echo x >|.codeflow/policy.json",
        ] {
            assert!(
                has_rule(&evaluate(cmd, &ctx(&p, "feat/x")), "git.hook_integrity"),
                "{cmd}"
            );
        }
    }

    #[test]
    fn test_b3_fd_dup_and_normal_redirect_not_flagged() {
        let p = default_policy();
        // fd duplication/close is not a file write; a redirect to a normal file
        // is fine — including the `>&`/`&>` forms whose target is an fd, not a
        // filename (the N1 fix must not over-block these).
        for cmd in [
            "git status 2>&1",
            "echo hi > out.txt",
            "echo hi 2> /tmp/err.log",
            "echo hi >& out.txt",
            "make 1>&2",
            "exec 3>&-",
            "cargo test &> out.txt",
        ] {
            assert!(evaluate(cmd, &ctx(&p, "feat/x")).is_empty(), "{cmd}");
        }
    }

    #[test]
    fn test_n1_both_streams_write_to_integrity_path_blocked() {
        let p = default_policy();
        // csh/bash `>&file` and `&>file` write BOTH streams to `file`. When that
        // file is an integrity path it is a disarm write, not an fd dup — the
        // round-2 `>&`-exclusion (added for `2>&1`) had over-excluded these.
        for cmd in [
            "echo x >&.codeflow/policy.json",
            "echo x >& .codeflow/policy.json",
            "echo x &>.codeflow/policy.json",
            "echo x &>>.codeflow/project.toml",
            "echo x >>&.git/hooks/pre-commit",
        ] {
            assert!(
                has_rule(&evaluate(cmd, &ctx(&p, "feat/x")), "git.hook_integrity"),
                "{cmd}"
            );
        }
    }

    #[test]
    fn test_b4_git_config_env_injection() {
        let p = default_policy();
        for cmd in [
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/dev/null git commit -m x",
            "GIT_CONFIG_PARAMETERS='core.hooksPath=/x' git commit -m x",
        ] {
            assert!(has_rule(&evaluate(cmd, &ctx(&p, "feat/x")), "git.hook_integrity"), "{cmd}");
        }
        // A non-hooksPath GIT_CONFIG_* injection is not an integrity concern.
        assert!(evaluate(
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.email GIT_CONFIG_VALUE_0=x git status",
            &ctx(&p, "feat/x")
        )
        .is_empty());
    }

    #[test]
    fn test_b6_env_prefixed_and_clustered_wrappers() {
        let p = default_policy();
        // Each hides a commit on main; strip_launchers (env/command/builtin/exec)
        // + clustered -c re-expose it.
        for cmd in [
            "bash -lc 'git commit -m x'",
            "env FOO=1 bash -c 'git commit -m x'",
            "env FOO=1 git commit -m x",
            "command git commit -m x",
            "exec git commit -m x",
            "builtin git commit -m x",
            "sh -ec 'git commit -m x'",
        ] {
            assert!(
                has_rule(&evaluate(cmd, &ctx(&p, "main")), "git.commit_to_protected"),
                "{cmd}"
            );
        }
    }

    #[test]
    fn test_b7_eval_wrapper() {
        let p = default_policy();
        assert!(has_rule(
            &evaluate("eval 'git commit -m x'", &ctx(&p, "main")),
            "git.commit_to_protected"
        ));
        assert!(has_rule(
            &evaluate("eval git commit -m x", &ctx(&p, "main")),
            "git.commit_to_protected"
        ));
    }

    #[test]
    fn test_round2_no_false_positives() {
        let p = default_policy();
        // Normal operations that MUST stay allowed (reviewer's FP set).
        assert!(evaluate("git config user.email you@example.com", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("git config --global user.name 'A B'", &ctx(&p, "feat/x")).is_empty());
        assert!(evaluate("bash script.sh", &ctx(&p, "main")).is_empty());
        assert!(evaluate("bash -x script.sh", &ctx(&p, "main")).is_empty());
        assert!(evaluate("env NODE_ENV=test npm test", &ctx(&p, "main")).is_empty());
        // `git -C <subdir>` resolving to a feature branch stays allowed.
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let resolver = |_: &Retarget<'_>| same_repo("feat/y");
        let report = evaluate_report_at(
            "git -C sub status",
            &ctx_with_dir_branch(&p, "main", &resolver),
            dir.path(),
        );
        assert!(report.violations.is_empty(), "{report:?}");
    }

    // -- data is not a command: heredoc bodies, quoted arguments, comments --

    #[test]
    fn test_heredoc_body_is_data() {
        // Prose written through a heredoc names commands without running
        // them: quoted and unquoted delimiters, `<<-`, and bodies with
        // backticks, apostrophes and `;` that only look like shell syntax.
        let p = default_policy();
        for cmd in [
            "python3 - <<'EOF'\ntext = \"Pull requests into main are merged by the operator only; never run gh pr merge.\"\nEOF",
            "cat > AGENTS.md <<'EOF'\n- Never run `gh pr merge`; the operator merges.\n- Don't `git push --force origin main`.\nEOF",
            "cat > AGENTS.md <<\"EOF\"\ngh pr merge 12 --squash\nEOF",
            "cat > notes.md <<EOF\ngh pr merge 12 --squash; git commit -m x\nEOF",
            "cat <<-EOF > notes.md\n\tgh pr merge 12\n\tEOF",
            "cat <<EOF\ngh pr merge \\$(12) and \\`gh pr merge 13\\`\nEOF",
            "git commit -F - <<'EOF'\nfix: x\n\n- then gh pr merge after review\nEOF",
            "cat <<'A' <<'B'\ngh pr merge 1\nA\ngh pr merge 2\nB",
            "gh pr create --title t --body \"$(cat <<'EOF'\nMerge with `gh pr merge 12`; the operator does it.\nEOF\n)\"",
            "git commit -m \"$(cat <<'EOF'\nfix: x\n\n- never `gh pr merge 12`\nEOF\n)\"",
            "x=$(cat <<'EOF'\n`gh pr merge 12`\nEOF\n)",
            "cat > f <<'EOF' && git add f\nnever `gh pr merge 12`\nEOF",
            "cat <<'EOF' | tee -a f | grep -c x\n`gh pr merge 12`\nEOF",
            "jq -n --arg b \"$(cat <<'EOF'\n`gh pr merge 12`\nEOF\n)\" '$b'",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_quoted_arguments_and_comments_are_data() {
        let p = default_policy();
        for cmd in [
            "echo 'run gh pr merge; then git push --force origin main'",
            "echo \"never run gh pr merge\"",
            "python3 -c \"print('gh pr merge 12; git commit -m x')\"",
            "printf '%s\\n' 'git commit -m x' '`gh pr merge 12`'",
            "ls # later: gh pr merge 12; git push --force origin main",
            "# don't run `gh pr merge`\nls",
            "ls;# gh pr merge 12",
        ] {
            let v = evaluate(cmd, &ctx(&p, "main"));
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_real_invocations_around_data_still_caught() {
        // A real invocation in command position is caught wherever it sits:
        // chained, piped, substituted, wrapped, fed to a shell as a heredoc
        // script, substituted inside an unquoted heredoc body, after a
        // heredoc's terminator, or after a heredoc that never terminates.
        let p = default_policy();
        for cmd in [
            "ls && gh pr merge 12",
            "ls; gh pr merge 12",
            "echo y | gh pr merge 12",
            "echo $(gh pr merge 12)",
            "echo `gh pr merge 12`",
            "echo \"see `gh pr merge 12`\"",
            "bash -c \"gh pr merge 12\"",
            "bash <<'EOF'\ngh pr merge 12\nEOF",
            "sh -s <<EOF\nls\ngh pr merge 12\nEOF",
            "cat <<'EOF' | sh\ngh pr merge 12\nEOF",
            "cat <<EOF\n$(gh pr merge 12)\nEOF",
            "cat <<EOF\n`gh pr merge 12`\nEOF",
            "cat > f <<'EOF'\ntext\nEOF\ngh pr merge 12",
            "cat <<'EOF'\ngh pr merge 12",
            "cat <<$'EOF'\ngh pr merge 12\nEOF",
            "bash -c \"$(cat <<'EOF'\ngh pr merge 12\nEOF\n)\"",
            "eval \"$(cat <<'EOF'\ngh pr merge 12\nEOF\n)\"",
            "sh <<< \"$(cat <<'EOF'\ngh pr merge 12\nEOF\n)\"",
            "$(cat <<'EOF'\ngh pr merge 12\nEOF\n)",
            "cat <<'EOF' | \\\nbash\ngh pr merge 12\nEOF",
            "cat <<'EOF' |\ngh pr merge 12\nEOF\nbash",
            "$SHELL <<'EOF'\ngh pr merge 12\nEOF",
            "ssh host <<'EOF'\ngh pr merge 12\nEOF",
            "sudo -s <<'EOF'\ngh pr merge 12\nEOF",
            "make -f - <<'EOF'\nall:\n\tgh pr merge 12\nEOF",
            "x=$[1<<2]\ngh pr merge 12\n2]",
            "bash -c 2>/dev/null \"gh pr merge 12\"",
            "awk '{system($0)}' <<'EOF'\ngh pr merge 12\nEOF",
            "perl -ne 'system $_' <<'EOF'\ngh pr merge 12\nEOF",
            "sed e <<'EOF'\ngh pr merge 12\nEOF",
            "git -c alias.x='!sh' x <<'EOF'\ngh pr merge 12\nEOF",
            "cat <<'EOF' | git -c alias.x='!sh' x\ngh pr merge 12\nEOF",
            "cat <<'EOF' | { bash; }\ngh pr merge 12\nEOF",
            "cat <<'EOF' | (bash)\ngh pr merge 12\nEOF",
            "(cat <<'EOF'\ngh pr merge 12\nEOF\n) | bash",
            "cat <<'EOF' > >(sh)\ngh pr merge 12\nEOF",
            "echo \"$(cat <<'EOF'\ngh pr merge 12\nEOF\n)\" | bash",
            "printf '%s\\n' \"$(cat <<'EOF'\ngh pr merge 12\nEOF\n)\" | sh",
            "(bash) <<'EOF'\ngh pr merge 12\nEOF",
            "{ bash; } <<'EOF'\ngh pr merge 12\nEOF",
            "tee >(sh) <<'EOF'\ngh pr merge 12\nEOF",
            "(( x = 1 << 2 ))\ngh pr merge 12\n2",
            "echo $(true)#; gh pr merge 12",
            "(( 1 #)); gh pr merge 12",
        ] {
            let v = evaluate(cmd, &ctx(&p, "feat/x"));
            assert!(has_rule(&v, "git.pr_merge_to_protected"), "{cmd}: {v:?}");
        }
        for cmd in [
            "cat > f <<'EOF'\ntext\nEOF\ngit commit -m x",
            "echo 'text' && git commit -m x",
            "echo ok # note\ngit commit -m x",
            "git \\\ncommit -m x",
            "bash -c \"$(cat <<'EOF'\ngit commit -m x\nEOF\n)\"",
            "git checkout feat/x -- f && git commit -m x",
            "git checkout feat/x f && git commit -m x",
            "(bash) <<'EOF'\ngit commit -m x\nEOF",
        ] {
            let v = evaluate(cmd, &ctx(&p, "main"));
            assert!(has_rule(&v, "git.commit_to_protected"), "{cmd}: {v:?}");
        }
    }

    // -- chained checkout in a retargeted directory --

    #[test]
    fn test_retargeted_switch_then_commit_allowed() {
        // The target repo is on main, but the chain first moves it to a new
        // feature branch; the commit lands there.
        let p = default_policy();
        let resolver = |_: &Retarget<'_>| same_repo("main");
        for cmd in [
            "cd /repo && git switch -c feat/x && git commit -m x",
            "cd /repo && git checkout -b feat/x && git commit -m x",
            "git -C /repo switch -c feat/x && git -C /repo commit -m x",
            "git -C /repo switch -c feat/x && git -C /repo/ commit -m x",
        ] {
            let v = fixture_report(cmd, &ctx_with_dir_branch(&p, "main", &resolver)).violations;
            assert!(v.is_empty(), "{cmd}: {v:?}");
        }
    }

    #[test]
    fn test_retargeted_switch_does_not_leak() {
        // A switch in one directory says nothing about another directory or
        // the session, and a switch back to main is tracked too.
        let p = default_policy();
        let on_main = |_: &Retarget<'_>| same_repo("main");
        let on_feat = |_: &Retarget<'_>| same_repo("feat/y");
        for (cmd, resolver, session) in [
            (
                "git -C /a switch -c feat/x && git -C /b commit -m x",
                &on_main as &dyn Fn(&Retarget<'_>) -> Option<TargetRepo>,
                "feat/s",
            ),
            (
                "git -C /a switch -c feat/x && git commit -m x",
                &on_main as &dyn Fn(&Retarget<'_>) -> Option<TargetRepo>,
                "main",
            ),
            (
                "cd /repo && git switch main && git commit -m x",
                &on_feat as &dyn Fn(&Retarget<'_>) -> Option<TargetRepo>,
                "feat/s",
            ),
            (
                "cd /repo && git checkout feat/x -- f && git commit -m x",
                &on_main as &dyn Fn(&Retarget<'_>) -> Option<TargetRepo>,
                "feat/s",
            ),
            (
                "git -C /repo checkout feat/x -- f && git -C /repo commit -m x",
                &on_main as &dyn Fn(&Retarget<'_>) -> Option<TargetRepo>,
                "feat/s",
            ),
        ] {
            let v = evaluate(cmd, &ctx_with_dir_branch(&p, session, resolver));
            assert!(has_rule(&v, "git.commit_to_protected"), "{cmd}: {v:?}");
        }
    }

    // -- TSK-112: judge a git op by the repository it targets --

    /// A resolver over fixed repositories. `/scratch` and `/work/scratch` are
    /// other repositories on a feature branch with their own policy;
    /// `/scratch-main` has no policy file, so the defaults protect its `main`;
    /// `/release-repo` protects `release/*`; `/session/.git` is the session
    /// repository's git dir, on `main`.
    fn fixture_resolver(spec: &Retarget<'_>) -> Option<TargetRepo> {
        let other = |branch: &str, policy: GitPolicy| {
            Some(TargetRepo {
                branch: branch.to_string(),
                policy: Some(policy),
                root: None,
                case_insensitive: true,
            })
        };
        match (spec.path, spec.git_dir) {
            ("/scratch" | "/work/scratch", false) => other("feat/x", GitPolicy::default()),
            ("/scratch-main" | "/aliased" | "/unreadable", false) => {
                other("main", GitPolicy::default())
            }
            ("/release-repo", false) => other("release/1.0", release_policy()),
            ("/session/.git", true) => same_repo("main"),
            _ => None,
        }
    }

    fn blocks(v: &[Violation]) -> bool {
        v.iter().any(|x| x.level == PolicyLevel::Block)
    }

    // R3-1: a substitution at or before the git subcommand, or in a global
    // option, decides which command runs; the command is unclassifiable and
    // blocks, and the message says how to rewrite it.
    #[test]
    fn test_tsk112_substitution_before_the_subcommand_blocks() {
        for (cmd, session) in [
            (
                "git $(printf '') commit --allow-empty -m \"fix: probe\"",
                "main",
            ),
            (
                "git `printf ''` commit --allow-empty -m \"fix: probe\"",
                "main",
            ),
            (
                "git $(printf -- '--no-pager') commit --allow-empty -m \"fix: probe\"",
                "main",
            ),
            (
                "git -C /scratch-main $(printf '') commit --allow-empty -m \"fix: probe\"",
                "feat/s",
            ),
            ("git \"$(printf commit)\" -m x", "feat/s"),
            ("git -c \"$(printf x=y)\" commit -m x", "feat/s"),
            ("$(printf git) push origin main", "feat/s"),
            ("command `printf git` push origin main", "feat/s"),
            ("git push origin \"$(printf main)\"", "feat/s"),
            ("git commit -m $(printf 'x --no-verify')", "main"),
        ] {
            let r = report(cmd, session);
            assert!(blocks(&r.violations), "{cmd}: {:?}", r.violations);
            let v = r
                .violations
                .iter()
                .find(|v| {
                    v.message
                        .starts_with("command unresolved: a command substitution in")
                })
                .unwrap_or_else(|| panic!("{cmd}: {:?}", r.violations));
            assert_eq!(v.level, PolicyLevel::Block, "{cmd}");
            assert!(v.remedy.contains("literally"), "{}", v.remedy);
        }
        // Quoted message values and read-only subcommands stay classifiable.
        for cmd in [
            "git commit -m \"$(printf 'fix: x')\"",
            "git commit -am \"$(printf 'fix: x')\"",
            "git commit --message=\"$(printf 'fix: x')\"",
            "git merge --no-ff -m \"$(printf 'merge x')\" feat/y",
            "git log \"$(git merge-base a b)\"..HEAD",
            "git show $(git rev-parse HEAD)",
        ] {
            let r = report(cmd, "feat/s");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
    }

    // R3-1, property style: a substitution inserted at, or attached to, any
    // argv position up to and including the subcommand never yields an allow.
    #[test]
    fn test_tsk112_no_placeholder_before_the_subcommand_allows() {
        let bases: [(&str, usize); 5] = [
            ("git commit --allow-empty -m x", 1),
            ("git -C /scratch-main commit -m x", 3),
            ("git --no-pager -C /scratch push origin main", 4),
            ("git -c core.editor=true merge --no-ff feat/y", 3),
            ("git reset --hard HEAD~1", 1),
        ];
        let subs = [
            "$(printf '')",
            "`printf ''`",
            "\"$(printf '')\"",
            "$(printf -- --no-pager)",
        ];
        let mut cases = 0;
        for (base, sub_at) in bases {
            let words: Vec<&str> = base.split(' ').collect();
            for s in subs {
                for pos in 1..=sub_at + 1 {
                    let mut inserted = words.clone();
                    inserted.insert(pos, s);
                    let cmd = inserted.join(" ");
                    // Just after the subcommand, an unknown argument of a
                    // current-branch subcommand matters only on a protected
                    // target (R4-1); the main session covers that position.
                    let sessions: &[&str] = if pos > sub_at {
                        &["main"]
                    } else {
                        &["main", "feat/s"]
                    };
                    for &session in sessions {
                        let r = report(&cmd, session);
                        assert!(
                            blocks(&r.violations),
                            "{cmd} ({session}): {:?}",
                            r.violations
                        );
                        cases += 1;
                    }
                }
                for pos in 1..=sub_at {
                    for attached in [format!("{s}{}", words[pos]), format!("{}{s}", words[pos])] {
                        let mut joined = words.clone();
                        joined[pos] = &attached;
                        let cmd = joined.join(" ");
                        for session in ["main", "feat/s"] {
                            let r = report(&cmd, session);
                            assert!(
                                blocks(&r.violations),
                                "{cmd} ({session}): {:?}",
                                r.violations
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert!(cases > 200, "{cases}");
    }

    /// An alias reader over fixed configuration. The session defines `ci`
    /// (commit) and `st` (status); `/aliased` defines `x` (commit), `sh` (a
    /// `!` shell alias), `opt` (starts with an option), `loop` (itself) and
    /// `quoted` (split by quotes); `/unreadable` cannot be read. The command's
    /// own `-c alias.<name>=…` wins, and `-c include.path=/aliases.ini`
    /// defines `x` as commit.
    fn fixture_alias(q: &AliasQuery<'_>) -> AliasAnswer {
        let mut found: Option<&str> = match (q.target.map(|t| t.path), q.name) {
            (None, "ci") | (Some("/aliased"), "x") => Some("commit"),
            (None, "st") => Some("status --short"),
            (Some("/aliased"), "sh") => Some("!git commit"),
            (Some("/aliased"), "opt") => Some("-C /elsewhere commit"),
            (Some("/aliased"), "loop") => Some("loop"),
            (Some("/aliased"), "quoted") => Some("commit -m 'a b'"),
            (Some("/unreadable"), _) => {
                return AliasAnswer::Unreadable("fixture".to_string());
            }
            _ => None,
        };
        let key = format!("alias.{}", q.name);
        for setting in q.config {
            if let Some((k, v)) = setting.split_once('=') {
                if k == key {
                    found = Some(v);
                } else if k == "include.path" && v == "/aliases.ini" && q.name == "x" {
                    found = Some("commit");
                }
            }
        }
        found.map_or(AliasAnswer::NotAlias, |v| {
            AliasAnswer::Expansion(v.to_string())
        })
    }

    fn report(cmd: &str, session: &str) -> Evaluation {
        let p = default_policy();
        fixture_report(cmd, &ctx_with_dir_branch(&p, session, &fixture_resolver))
    }

    // Branch answers remain controlled by these branch-tracker tests. The
    // command-source reader also needs actual repository configuration, so
    // materialize the named repositories instead of relying on host paths.
    fn fixture_report(command: &str, context: &GuardContext<'_>) -> Evaluation {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().to_str().unwrap().replace('\\', "/");
        for name in [
            "session",
            "session/scratch",
            "session/work/scratch",
            "repo",
            "other",
            "scratch",
            "scratch-main",
            "work",
            "work/scratch",
            "release-repo",
            "aliased",
        ] {
            let repo = git2::Repository::init(temp.path().join(name)).unwrap();
            let mut config = repo.config().unwrap();
            config.set_str("alias.st", "status --short").unwrap();
            config.set_str("alias.ci", "commit").unwrap();
            if name == "aliased" {
                for (key, value) in [
                    ("x", "commit"),
                    ("sh", "!git commit"),
                    ("opt", "-C /elsewhere commit"),
                    ("loop", "loop"),
                    ("quoted", "commit -m 'a b'"),
                ] {
                    config.set_str(&format!("alias.{key}"), value).unwrap();
                }
            }
        }
        std::fs::write(temp.path().join("aliases.ini"), "[alias]\nx = commit\n").unwrap();
        let command = command.replace("cd / &&", &format!("cd {prefix} &&"));
        let paths = regex::Regex::new(r#"(^|[ ="'])/(?:work/scratch|scratch-main|release-repo|aliases\.ini|session|scratch|aliased|other|repo|work)\b"#).unwrap();
        let command = paths.replace_all(&command, |captures: &regex::Captures<'_>| {
            let separator = &captures[1];
            format!("{separator}{prefix}{}", &captures[0][separator.len()..])
        });
        let target = |spec: &Retarget<'_>| {
            context.dir_target_lookup.unwrap()(&Retarget {
                path: spec.path.strip_prefix(&prefix).unwrap_or(spec.path),
                git_dir: spec.git_dir,
            })
        };
        let alias = |query: &AliasQuery<'_>| {
            let mapped = query.target.map(|spec| Retarget {
                path: spec.path.strip_prefix(&prefix).unwrap_or(spec.path),
                git_dir: spec.git_dir,
            });
            let config: Vec<String> = query
                .config
                .iter()
                .map(|value| value.replace(&prefix, ""))
                .collect();
            context.alias_lookup.unwrap()(&AliasQuery {
                target: mapped,
                config: &config,
                environment: query.environment,
                name: query.name,
            })
        };
        let context = GuardContext {
            policy: context.policy,
            current_branch: context.current_branch,
            integrate_token: context.integrate_token,
            pr_base_lookup: context.pr_base_lookup,
            dir_target_lookup: Some(&target),
            alias_lookup: Some(&alias),
            branch_lookup: context.branch_lookup,
            discard_lookup: context.discard_lookup,
            root_checkout: context.root_checkout,
        };
        evaluate_report_at(&command, &context, &temp.path().join("session"))
    }

    // Aliases (TSK-112, primary ruling after round 4): a subcommand that is
    // not a builtin is judged by the alias it expands to; one the guard
    // cannot read is unclassifiable.
    #[test]
    fn test_tsk112_aliases_are_judged_by_their_expansion() {
        let has = |r: &Evaluation, rule: &str| r.violations.iter().any(|v| v.rule == rule);
        // Codex round 4 reproductions and their relatives, on main.
        for cmd in [
            "git -c alias.x=commit x --allow-empty -m \"$(printf x)\"",
            "git -c alias.x=commit x $(printf '') --allow-empty -m x",
            "git -c include.path=/aliases.ini x --allow-empty -m \"$(printf x)\"",
            "git -c include.path=/aliases.ini x $(printf '') --allow-empty -m x",
            "git ci --allow-empty -m x",
            "git -c alias.y=ci y -m x",
        ] {
            let r = report(cmd, "main");
            assert!(blocks(&r.violations), "{cmd}: {:?}", r.violations);
            assert!(
                has(&r, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
        // The alias is read in the repository the op targets.
        let r = report("git -C /aliased x -m y", "feat/s");
        assert!(has(&r, "git.commit_to_protected"), "{:?}", r.violations);
        // The expansion is judged like a literal command.
        let r = report("git -c alias.x='commit --no-verify' x -m y", "main");
        assert!(has(&r, "git.no_verify_bypass"), "{:?}", r.violations);
        let r = report("git -c alias.p=push p origin main", "feat/s");
        assert!(has(&r, "git.push_to_protected"), "{:?}", r.violations);
        // Aliases the guard cannot read are unclassifiable, on any branch.
        for cmd in [
            "git -C /aliased sh",
            "git -C /aliased opt",
            "git -C /aliased loop",
            "git -C /unreadable x -m y",
            "git -c alias.x='!git commit' x -m y",
            "git --config-env=alias.x=V x -m y",
            "git --config-env alias.x=V x -m y",
            "GIT_CONFIG_GLOBAL=/tmp/g git x -m y",
            "export GIT_CONFIG_COUNT=1; git x -m y",
            "HOME=/tmp git x -m y",
            "unset HOME; git x -m y",
            "XDG_CONFIG_HOME=/tmp git x -m y",
            "git -C \"$UNSET\" x -m y",
        ] {
            let r = report(cmd, "feat/s");
            assert!(blocks(&r.violations), "{cmd}: {:?}", r.violations);
            assert!(
                r.violations
                    .iter()
                    .any(|v| v.message.contains("an alias the guard cannot resolve")),
                "{cmd}: {:?}",
                r.violations
            );
        }
        // Without an alias reader, a subcommand that is not a builtin blocks.
        let p = default_policy();
        assert!(blocks(&evaluate("git frobnicate", &ctx(&p, "feat/x"))));
        // Controls: a builtin wins over an alias of its name, as in git; an
        // alias to a read-only command and a commit
        // alias on a feature branch pass.
        for (cmd, session) in [
            ("git -c alias.log=commit log", "main"),
            ("git st", "main"),
            ("git ci -m x", "feat/s"),
            ("git -c alias.x=commit x -m y", "feat/s"),
            ("echo \"$HOME\" && git -c alias.x=status x", "main"),
            ("CODEFLOW_HOME=/tmp git -c alias.x=status x", "main"),
        ] {
            let r = report(cmd, session);
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
        // Unknown programs can carry commands outside the catalog.
        assert!(has(&report("git frobnicate", "main"), "git.hook_integrity"));
    }

    #[test]
    fn test_tsk112_alias_values_split_like_git() {
        assert_eq!(
            split_alias("commit -m 'a b'"),
            Some(vec!["commit".into(), "-m".into(), "a b".into()])
        );
        assert_eq!(
            split_alias(" a \"b c\"  d\\ e "),
            Some(vec!["a".into(), "b c".into(), "d e".into()])
        );
        assert_eq!(split_alias("a 'b"), None);
        assert_eq!(split_alias("a\\"), None);
        assert!(configuration_environment_change("HOME=/x git y").is_some());
        assert!(configuration_environment_change("unset HOME").is_some());
        assert!(configuration_environment_change("git -C \"$HOME/r\" y").is_none());
        assert!(configuration_environment_change("git -C ${HOME}/r y").is_none());
        assert!(configuration_environment_change("CODEFLOW_HOME=1 git y").is_none());
    }

    // A rebase given a `<branch>` checks it out and rewrites it: that branch
    // is the one judged (primary ruling after round 4).
    #[test]
    fn test_tsk112_rebase_judges_its_branch_argument() {
        for cmd in [
            "git rebase feat/y main",
            "git rebase --onto feat/z feat/y main",
            "git rebase --onto=feat/z feat/y main",
            "git rebase --root main",
            "git rebase -s ours -X theirs feat/y main",
            "git rebase -x 'make test' --exec 'true' feat/y master",
            "git rebase -i --autosquash feat/y -- main",
        ] {
            let r = report(cmd, "feat/s");
            assert!(
                r.violations
                    .iter()
                    .any(|v| v.rule == "git.hard_reset_protected" && v.level == PolicyLevel::Block),
                "{cmd}: {:?}",
                r.violations
            );
        }
        for (cmd, session) in [
            ("git rebase main", "feat/s"),
            ("git rebase --onto main feat/y", "feat/s"),
            ("git rebase main feat/s", "feat/s"),
            ("git rebase --continue", "feat/s"),
            ("git rebase -S feat/y", "feat/s"),
            ("git rebase feat/y feat/x", "main"),
        ] {
            let r = report(cmd, session);
            assert!(
                r.violations.is_empty(),
                "{cmd} ({session}): {:?}",
                r.violations
            );
        }
        assert!(blocks(&report("git rebase main", "main").violations));
        // The rebased branch stays checked out for the rest of the line.
        let mut p = default_policy();
        p.hard_reset_protected = PolicyLevel::Off;
        let c = ctx_with_dir_branch(&p, "feat/s", &fixture_resolver);
        let r = evaluate_report("git rebase feat/y main && git commit -m x", &c);
        assert!(blocks(&r.violations), "{:?}", r.violations);
        let c = ctx_with_dir_branch(&p, "main", &fixture_resolver);
        let r = evaluate_report("git rebase main feat/x && git commit -m x", &c);
        assert!(r.violations.is_empty(), "{:?}", r.violations);
    }

    // A git command inside a control structure is judged like any other
    // (found while pinning round 5; it predates TSK-112).
    #[test]
    fn test_tsk112_control_structure_bodies_are_judged() {
        for cmd in [
            "for i in 1 2; do git commit -m y; done",
            "if true; then git commit -m y; fi",
            "if false; then :; else git commit -m y; fi",
            "if false; then :; elif git commit -m y; then :; fi",
            "while true; do git commit -m y; done",
            "until false; do git commit -m y; done",
            "select x in a; do git commit -m y; done",
            "if git commit -m y; then :; fi",
            "! git commit -m y",
            "time git commit -m y",
            "time -p git commit -m y",
            "case x in a) git commit -m y;; esac",
            "for i in 1; do then_x=1; git commit -m y; done",
        ] {
            let r = report(cmd, "main");
            assert!(
                r.violations
                    .iter()
                    .any(|v| v.rule == "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
        let r = report("while true; do git push origin main; done", "feat/s");
        assert!(blocks(&r.violations), "{:?}", r.violations);
        // A directory move inside a body leaves later targets unresolved.
        let r = report(
            "if true; then cd /scratch-main; fi; git commit -m y",
            "feat/s",
        );
        assert!(blocks(&r.violations), "{:?}", r.violations);
        for cmd in [
            "for i in 1 2; do git status; done",
            "if true; then git log; fi",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
    }

    // R5-1: a branch move can fail, so it narrows the branch only for the
    // rest of its `&&` list; after `;` or a newline the earlier branch stays
    // a candidate. The same holds in retargeted repositories and for a rebase
    // that comes from an alias.
    #[test]
    fn test_tsk112_branch_moves_narrow_only_across_and() {
        for cmd in [
            "git rebase does-not-exist feat/x; git commit --allow-empty -m x",
            "git rebase does-not-exist feat/x\ngit commit --allow-empty -m x",
            "git checkout does-not-exist; git commit -m x",
            "git checkout feat/y\ngit commit -m x",
            "git switch feat/y && git commit -m x; git commit -m y",
            "git -c alias.rb=rebase rb does-not-exist feat/x; git commit -m x",
            "(git checkout feat/y) && git commit -m x",
            "echo \"$(git checkout feat/y)\" && git commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(
                r.violations
                    .iter()
                    .any(|v| v.rule == "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
        for cmd in [
            "git -C /scratch-main rebase nope feat/x; git -C /scratch-main commit -m x",
            "git -C /scratch-main checkout feat/q\ngit -C /scratch-main commit -m x",
        ] {
            let r = report(cmd, "feat/s");
            assert!(blocks(&r.violations), "{cmd}: {:?}", r.violations);
        }
        // Proven by `&&`: the op runs only after the move succeeded.
        for (cmd, session) in [
            (
                "git rebase does-not-exist feat/x && git commit --allow-empty -m x",
                "main",
            ),
            (
                "git rebase main feat/x && git commit --allow-empty -m x",
                "main",
            ),
            ("git checkout feat/y && git commit -m x", "main"),
            (
                "git -c alias.rb=rebase rb main feat/x && git commit -m x",
                "main",
            ),
            (
                "git -C /scratch-main checkout feat/q && git -C /scratch-main commit -m x",
                "feat/s",
            ),
        ] {
            let r = report(cmd, session);
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
        // A move at one of several places narrows none of them: here the
        // checkout may have run in the session if the first `cd` failed.
        let r = report(
            "cd /scratch-main; git checkout feat/q && cd /scratch-main && git commit -m x",
            "feat/s",
        );
        assert!(blocks(&r.violations), "{:?}", r.violations);
        // A checkout the guard cannot place may have moved any repository.
        let r = report(
            "git -C \"$UNSET\" checkout main && git -C /scratch commit -m x",
            "feat/s",
        );
        assert!(blocks(&r.violations), "{:?}", r.violations);
    }

    // R5-2: an alias is read from disk before the line runs, so after an
    // earlier config write (or a branch move, which conditional includes
    // read) a subcommand that is not a builtin is unclassifiable.
    #[test]
    fn test_tsk112_config_changes_earlier_in_the_line() {
        for cmd in [
            "git config alias.x commit; git x --allow-empty -m y",
            "git config include.path /aliases.ini; git x -m y",
            "git config set alias.x commit && git x -m y",
            "git config --add alias.x commit; git x -m y",
            "git -c alias.c=config c alias.x commit; git x -m y",
            "echo \"$(git config alias.x commit)\"; git x -m y",
            "(git config alias.x commit); git x -m y",
            "printf '[alias] x = commit' >> .git/config; git x -m y",
            "git config --unset alias.x; git x -m y",
            "git config --edit; git x -m y",
            "for i in 1 2; do git x -m y; git config alias.x commit; done",
            "git checkout feat/y && git st",
        ] {
            let r = report(cmd, "main");
            assert!(
                r.violations
                    .iter()
                    .any(|v| v.message.contains("an alias the guard cannot resolve")),
                "{cmd}: {:?}",
                r.violations
            );
        }
        // Reads and queries change nothing; builtins need no alias.
        for cmd in [
            "git config --get alias.x; git st",
            "git config alias.x; git st",
            "git config --list; git st",
            "git config get user.name && git st",
            "git config alias.x commit; git status",
            "git st; git config alias.x commit",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
    }

    // R4-1: classification uncertainty never ends the judgment early. With
    // `commit_to_protected: block`, a commit on main blocks whatever level
    // `local_ref_protection` has, on both reproduced forms.
    #[test]
    fn test_tsk112_uncertainty_keeps_the_protected_commit_check() {
        let forms = [
            "git commit --allow-empty -m x --author=\"$(printf 'X <x@example.com>')\"",
            "git commit $(printf '') --allow-empty -m x",
        ];
        for local in [PolicyLevel::Off, PolicyLevel::Warn, PolicyLevel::Block] {
            let mut p = default_policy();
            p.commit_to_protected = PolicyLevel::Block;
            p.local_ref_protection = local;
            for cmd in forms
                .iter()
                .copied()
                .chain(["git commit --allow-empty -m x"])
            {
                let r = evaluate_report(cmd, &ctx_with_dir_branch(&p, "main", &fixture_resolver));
                assert!(
                    blocks(&r.violations),
                    "{cmd} ({local:?}): {:?}",
                    r.violations
                );
                assert!(
                    r.violations
                        .iter()
                        .any(|v| v.rule == "git.commit_to_protected"
                            && v.level == PolicyLevel::Block),
                    "{cmd} ({local:?}): {:?}",
                    r.violations
                );
            }
            // A warning never authorizes: with every exposed rule at warn,
            // the verdict still carries the warning.
            let mut w = p.clone();
            w.commit_to_protected = PolicyLevel::Warn;
            for cmd in forms {
                let r = evaluate_report(cmd, &ctx_with_dir_branch(&w, "main", &fixture_resolver));
                assert!(
                    r.violations.iter().any(|v| v.level == PolicyLevel::Warn),
                    "{cmd} ({local:?}): {:?}",
                    r.violations
                );
            }
            // On a feature branch the target is not protected, so unknown
            // commit arguments cannot reach a protected branch.
            for cmd in forms {
                let r = evaluate_report(cmd, &ctx_with_dir_branch(&p, "feat/s", &fixture_resolver));
                assert!(
                    r.violations.is_empty(),
                    "{cmd} ({local:?}): {:?}",
                    r.violations
                );
            }
        }
        // Default policy: both forms block on main.
        for cmd in forms {
            assert!(blocks(&report(cmd, "main").violations), "{cmd}");
        }
        // A warning from the uncertainty never ends the judgment: the
        // `--no-verify` check on a protected branch still blocks.
        let mut w = default_policy();
        w.commit_to_protected = PolicyLevel::Warn;
        w.local_ref_protection = PolicyLevel::Off;
        for cmd in [
            "git commit --no-verify --author=\"$(printf 'X <x@example.com>')\" -m x",
            "git commit $(printf '') --no-verify -m x",
        ] {
            let r = evaluate_report(cmd, &ctx_with_dir_branch(&w, "main", &fixture_resolver));
            assert!(
                r.violations
                    .iter()
                    .any(|v| v.rule == "git.no_verify_bypass" && v.level == PolicyLevel::Block),
                "{cmd}: {:?}",
                r.violations
            );
        }
        // The uncertainty is judged under each candidate target's policy,
        // and the strictest of them wins.
        let mut lax = default_policy();
        for level in [
            &mut lax.commit_to_protected,
            &mut lax.merge_to_protected,
            &mut lax.push_to_protected,
            &mut lax.force_push_protected,
            &mut lax.delete_protected,
            &mut lax.hard_reset_protected,
            &mut lax.local_ref_protection,
            &mut lax.hook_integrity,
        ] {
            *level = PolicyLevel::Warn;
        }
        for (cmd, session) in [
            ("git -C /scratch-main $(printf '') commit -m x", "feat/s"),
            ("cd /scratch-main; git $(printf '') commit -m x", "main"),
        ] {
            let r = evaluate_report(cmd, &ctx_with_dir_branch(&lax, session, &fixture_resolver));
            assert!(blocks(&r.violations), "{cmd}: {:?}", r.violations);
        }
        // A rebase's `<branch>` argument checks that branch out first, so an
        // unknown rebase argument blocks from a feature branch too.
        for cmd in [
            "git rebase feat/y \"$(printf main)\"",
            "git rebase --onto x y $(printf main)",
        ] {
            assert!(blocks(&report(cmd, "feat/s").violations), "{cmd}");
        }
        // With no subcommand at all, the uncertainty still blocks.
        let r = report("git -c \"$(printf alias.x=commit)\"", "feat/s");
        assert!(blocks(&r.violations), "{:?}", r.violations);
    }

    // Regression: the path held in a variable used to fall back to the
    // session's `main` and block (3.0.0 probe: exit 2 on `R=…; git -C "$R"`).
    #[test]
    fn test_tsk112_variable_path_judged_by_its_target() {
        for cmd in [
            "R=/scratch; git -C \"$R\" commit -m x",
            "R=/scratch && git -C \"$R\" commit -m x",
            "export R=/scratch\ngit -C \"${R}\" commit -m x",
            "D=/work; S=$D/scratch; git -C \"$S\" commit -m x",
            "R=/scratch; cd \"$R\" && git commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
            assert!(r.notes.is_empty(), "{cmd}: {:?}", r.notes);
        }
    }

    // Regression: a relative `-C` after a `cd` was read from the session cwd
    // (3.0.0 probe: exit 2 on `cd <dir> && git -C scratchf commit`).
    #[test]
    fn test_tsk112_relative_dash_c_after_cd() {
        for cmd in [
            "cd /work && git -C scratch commit -m x",
            "cd / && cd work && git -C scratch commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
    }

    // Regression: the target's own policy applies, so a pattern only it
    // protects blocks (it used to be judged by the session's list only).
    #[test]
    fn test_tsk112_target_only_protected_pattern_blocks() {
        for cmd in [
            "git -C /release-repo commit -m x",
            "cd /release-repo && git commit -m x",
            "git -C /release-repo commit -m \"$(echo x)\"",
        ] {
            let r = report(cmd, "feat/s");
            assert!(has_rule(&r.violations, "git.commit_to_protected"), "{cmd}");
            assert!(
                r.violations[0].message.contains("'release/1.0'"),
                "{cmd}: {:?}",
                r.violations
            );
        }
    }

    // Regression (wrong allow): `-C` plus `--git-dir`/`GIT_DIR` commits into
    // the git dir, which here is the session repository on `main`; only the
    // `-C` directory used to be read.
    #[test]
    fn test_tsk112_dash_c_with_git_dir_judges_the_git_dir() {
        for cmd in [
            "git -C /scratch --git-dir=/session/.git commit -m x",
            "git -C /scratch --git-dir /session/.git commit -m x",
            "git --git-dir=/session/.git -C /scratch commit -m x",
            "GIT_DIR=/session/.git git -C /scratch commit -m x",
            "git -C /scratch --git-dir=/session/.git commit -m \"$(echo x)\"",
            "export GIT_DIR=/session/.git; git -C /scratch commit -m x",
        ] {
            let r = report(cmd, "feat/s");
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
    }

    // The stricter reading: a repository with no policy file keeps the
    // default protection of `main` and `master`.
    #[test]
    fn test_tsk112_repo_without_policy_keeps_default_protection() {
        for cmd in [
            "git -C /scratch-main commit -m x",
            "R=/scratch-main; git -C \"$R\" commit -m x",
        ] {
            let r = report(cmd, "feat/s");
            assert!(has_rule(&r.violations, "git.commit_to_protected"), "{cmd}");
        }
    }

    // AC-3 (T112-4): an unresolved mutation target blocks, even from an
    // unprotected session, and the output names what could not be resolved
    // and how to make it resolvable. It never claims the target is safe.
    #[test]
    fn test_tsk112_unresolved_target_blocks_and_says_how_to_resolve() {
        for session in ["main", "feat/s"] {
            let r = report("git -C \"$DEST\" commit -m x", session);
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{session}"
            );
            let v = &r.violations[0];
            assert!(
                v.message.contains("target unresolved: `$DEST`"),
                "{}",
                v.message
            );
            assert!(
                v.message
                    .contains("the guard cannot prove it is not a protected branch"),
                "{}",
                v.message
            );
            assert!(v.remedy.contains("literal path") && v.remedy.contains("cd /path/to/repo &&"));
            assert_eq!(r.notes.len(), 1, "{:?}", r.notes);
            assert!(r.notes[0]
                .text
                .starts_with("`git commit`: target unresolved: `$DEST`"));
            assert!(r.notes[0].remedy.contains("literal path"), "{}", r.notes[0]);
        }
        // Status can run a configured filesystem monitor, so its unresolved
        // command settings refuse even though it does not mutate refs.
        let r = report("git -C \"$DEST\" status", "feat/s");
        assert!(
            has_rule(&r.violations, "git.hook_integrity"),
            "{:?}",
            r.violations
        );
        assert_eq!(r.notes.len(), 1);
    }

    // T112-3: a `cd` can fail, so after `;` the old directory stays a
    // candidate; `&&` proves the move.
    #[test]
    fn test_tsk112_failing_cd_keeps_the_old_directory() {
        for cmd in [
            "R=/scratch; cd \"$R\" > /absent/out; git commit -m x",
            "cd /scratch; git commit -m x",
            "cd /scratch && true; git commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(has_rule(&r.violations, "git.commit_to_protected"), "{cmd}");
            assert!(
                r.notes.is_empty(),
                "{cmd}: both directories resolve: {:?}",
                r.notes
            );
        }
        for cmd in [
            "R=/scratch; cd \"$R\" > /tmp/out && git commit -m x",
            "cd /scratch && git commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
        // From an unprotected session both candidates are unprotected.
        assert!(report("cd /scratch; git commit -m x", "feat/s")
            .violations
            .is_empty());
    }

    // T112-1: an escaped or quoted `$` is literal to the shell; the guard
    // never expands it.
    #[test]
    fn test_tsk112_escaped_dollar_is_not_expanded() {
        for cmd in [
            "R=/scratch; git -C \"\\$R\" commit -m x",
            "R=/scratch; git -C \\$R commit -m x",
            "R=\\$X; git -C \"$R\" commit -m x",
        ] {
            let r = report(cmd, "feat/s");
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
        // ANSI-C quoting is decoded (TSK-242 round six): `$'/scratch'` is
        // the path `/scratch`, judged as that path.
        assert_eq!(
            report("git -C $'/scratch' commit -m x", "feat/s")
                .violations
                .len(),
            report("git -C /scratch commit -m x", "feat/s")
                .violations
                .len()
        );
    }

    // T112-2: launcher environment (`env`, `command env`) is modeled; an
    // unmodeled `env` option or location variable leaves the target
    // unresolved.
    #[test]
    fn test_tsk112_launcher_environment_is_modeled() {
        for cmd in [
            "R=/scratch; env GIT_DIR=/session/.git git -C \"$R\" commit -m x",
            "R=/scratch; command env GIT_DIR=/session/.git git -C \"$R\" commit -m x",
            "env -u GIT_DIR git -C /scratch commit -m x",
            "env GIT_COMMON_DIR=/session/.git git -C /scratch commit -m x",
            "GIT_WORK_TREE=/x git -C /scratch commit -m x",
        ] {
            let r = report(cmd, "feat/s");
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
        let r = report("env FOO=1 git -C /scratch commit -m x", "main");
        assert!(r.violations.is_empty(), "{:?}", r.violations);
    }

    // A git op nested in a substitution runs in a subshell whose own `cd`
    // the tracker does not follow: its target is unresolved.
    #[test]
    fn test_tsk112_nested_moves_are_unresolved() {
        for cmd in [
            "echo \"$(cd /scratch-main && git commit -m x)\"",
            "echo \"$(R=/scratch-main; git -C \"$R\" commit -m x)\"",
        ] {
            let r = report(cmd, "feat/s");
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
        // Nothing moves inside: a nested literal target still resolves.
        let r = report(
            "echo \"$(git -C /scratch log -1)\"; git -C /scratch commit -m x",
            "main",
        );
        assert!(r.violations.is_empty(), "{:?}", r.violations);
    }

    // R2-1: a location word or assignment built from a substitution is
    // unknown; the shell puts the command's output there.
    #[test]
    fn test_tsk112_substituted_locations_are_unresolved() {
        for cmd in [
            "R=/scratch$(printf /protected); git -C \"$R\" commit -m x",
            "R=/scratch`printf /protected`; git -C \"$R\" commit -m x",
            "git -C \"$(printf /scratch)\" commit -m x",
            "git -C /scratch --git-dir=\"$(printf /x)\" commit -m x",
            "cd \"$(printf /scratch)\" && git commit -m x",
            "git -C \"$(printf /scratch)\" commit -m x | cat",
            "$(printf cd) /scratch-main; git commit -m x",
        ] {
            let r = report(cmd, "feat/s");
            assert!(blocks(&r.violations), "{cmd}: {:?}", r.violations);
        }
        // A substitution in the message does not touch the location.
        for cmd in [
            "git -C /scratch commit -m \"$(printf 'fix: x')\"",
            "cd /scratch && git commit -m \"`printf x`\"",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
    }

    // R2-2: `&&` stays proven across a continuation newline or comment; a
    // newline after a complete command is still a sequence.
    #[test]
    fn test_tsk112_and_list_continues_across_newlines() {
        for cmd in [
            "cd /scratch &&\ngit commit -m x",
            "cd /scratch && # into the scratch repo\ngit commit -m x",
            "cd /scratch &&\n\n  git commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(r.violations.is_empty(), "{cmd}: {:?}", r.violations);
        }
        let r = report("cd /scratch\ngit commit -m x", "main");
        assert!(has_rule(&r.violations, "git.commit_to_protected"));
    }

    // Forms the tracker cannot follow stay unknown: `pushd -n` (it does
    // not move), a negated `cd`, and an assignment whose redirection can fail.
    #[test]
    fn test_tsk112_unmodeled_moves_stay_unknown() {
        for (cmd, session) in [
            ("pushd -n /scratch && git commit -m x", "main"),
            ("! cd /scratch-main && git commit -m x", "feat/s"),
            (
                "R=/scratch-main; export R=/scratch > /absent/x; git -C \"$R\" commit -m x",
                "feat/s",
            ),
            (
                "R=/scratch-main; R=/scratch 2>/absent/x; git -C \"$R\" commit -m x",
                "feat/s",
            ),
        ] {
            let r = report(cmd, session);
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
    }

    #[test]
    fn q4_plain_pushd_has_cd_semantics() {
        let allowed = report("pushd /scratch && git commit -m x", "main");
        assert!(allowed.violations.is_empty(), "{:?}", allowed.violations);
        let denied = report("pushd /scratch-main && git commit -m x", "feat/s");
        assert!(has_rule(&denied.violations, "git.commit_to_protected"));
    }

    // A commit message built by a heredoc substitution keeps the line flat.
    #[test]
    fn test_tsk112_heredoc_message_keeps_the_move_resolvable() {
        let cmd = "cd /scratch && git commit -m \"$(cat <<'EOF'\nfix: x (y)\nEOF\n)\"";
        let r = report(cmd, "main");
        assert!(r.violations.is_empty(), "{:?}", r.violations);
        let r = report("cd /scratch-main && git commit -m \"$(echo x)\"", "feat/s");
        assert!(has_rule(&r.violations, "git.commit_to_protected"));
    }

    // AC-3: moves the guard cannot be sure of never loosen the verdict: the
    // session repository (on `main`) stays a candidate.
    #[test]
    fn test_tsk112_uncertain_moves_never_loosen_the_verdict() {
        for cmd in [
            // A subshell's assignment does not reach the parent shell.
            "(R=/scratch); git -C \"$R\" commit -m x",
            // An assignment that runs only when an earlier command succeeds.
            "false && R=/scratch; git -C \"$R\" commit -m x",
            // A prefix assignment is not visible to its own expansion.
            "R=/scratch git -C \"$R\" commit -m x",
            // Single quotes keep `$R` literal.
            "R=/scratch; git -C '$R' commit -m x",
            "R=/scratch; unset R; git -C \"$R\" commit -m x",
            "R=/scratch; read R; git -C \"$R\" commit -m x",
            "R=~/scratch; git -C \"$R\" commit -m x",
            "test -d /x && cd /scratch; git commit -m x",
            "R=/scratch; source env.sh; git -C \"$R\" commit -m x",
            "cd /scratch && cd -; git commit -m x",
            "GIT_COMMON_DIR=/session/.git git -C /scratch commit -m x",
        ] {
            let r = report(cmd, "main");
            assert!(
                has_rule(&r.violations, "git.commit_to_protected"),
                "{cmd}: {:?}",
                r.violations
            );
        }
    }

    /// Run git in `dir` with the developer's configuration isolated.
    fn run_git(dir: &std::path::Path, args: &[&str]) {
        let out = crate::git::command()
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn real_repo(dir: &std::path::Path, branch: &str) {
        run_git(dir, &["init", "-q", "-b", branch]);
        run_git(
            dir,
            &[
                "-c",
                "user.email=t@e",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "chore: init",
            ],
        );
    }

    #[test]
    fn test_tsk112_read_target_reads_branch_and_whose_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let session = tmp.path().join("session");
        let owned = tmp.path().join("owned");
        let bare_policy = tmp.path().join("nopolicy");
        for (dir, branch) in [
            (&session, "main"),
            (&owned, "feat/x"),
            (&bare_policy, "main"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            real_repo(dir, branch);
        }
        std::fs::create_dir_all(session.join("sub")).unwrap();
        std::fs::create_dir_all(owned.join(".codeflow")).unwrap();
        std::fs::write(
            owned.join(".codeflow/policy.json"),
            r#"{"git":{"protected_branches":["trunk"]}}"#,
        )
        .unwrap();
        run_git(&owned, &["add", ".codeflow/policy.json"]);
        run_git(
            &owned,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e",
                "commit",
                "-qm",
                "chore: policy",
            ],
        );
        let common = session.join(".git");
        let read = |path: &str, git_dir: bool| {
            read_target(&session, Some(&common), &Retarget { path, git_dir })
        };

        // Inside the session repository: its branch, the session's policy.
        let inside = read("sub", false).expect("session subdir resolves");
        assert_eq!(inside.branch, "main");
        assert!(inside.policy.is_none());
        let git_dir = read(common.to_str().unwrap(), true).expect("session git dir");
        assert!(git_dir.policy.is_none());

        // Another repository with a policy file: its own rules.
        let other = read(owned.to_str().unwrap(), false).expect("other repo resolves");
        assert_eq!(other.branch, "feat/x");
        assert_eq!(
            other.policy.unwrap().protected_branches,
            vec!["trunk".to_string()]
        );

        // No policy file: the defaults, which protect main.
        let plain = read("../nopolicy", false).expect("relative path resolves");
        assert!(plain.policy.unwrap().branch_is_protected("main"));

        // Nothing there: unresolved.
        assert!(read("missing", false).is_none());
        assert!(read("$R", false).is_none());
    }

    /// `install` writes its destination; the sources it copies from stay in
    /// place (review round 19).
    #[test]
    fn install_writes_only_its_destination() {
        let words = |line: &str| {
            line.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        for (line, written) in [
            ("-m 644 a/rc /tmp/bak", vec!["/tmp/bak", "/tmp/bak/rc"]),
            ("-o root -g wheel a/rc b", vec!["b", "b/rc"]),
            ("-ma=r a/rc b", vec!["b", "b/rc"]),
            ("--mode 644 a/rc b", vec!["b", "b/rc"]),
            ("-t dir a/rc b/x", vec!["dir/rc", "dir/x"]),
            ("--target-directory=dir a/rc", vec!["dir/rc"]),
            ("-Dt dir a/rc", vec!["dir/rc"]),
            ("-D a/rc deep/b", vec!["deep/b", "deep/b/rc"]),
            ("-d one two", vec!["one", "two"]),
            ("-- -m b", vec!["b", "b/-m"]),
        ] {
            assert_eq!(
                copy_destinations(
                    "install",
                    &crate::security::unresolved::copy_read("install", &words(line)).unwrap()
                ),
                written,
                "{line}"
            );
        }
        // A known option that takes a word, after the destination, does
        // not move it; a file an option writes is a destination too; an
        // unlisted option makes every operand one (review round 22).
        let config = [".git", "config"].join("/");
        for (cmd, line, written) in [
            (
                "rsync",
                format!("-a p {config} --exclude foo"),
                vec![config.clone()],
            ),
            (
                "rsync",
                "-a p d/ --log-file=L".to_string(),
                vec!["L".to_string(), "d/".to_string()],
            ),
            (
                "cp",
                format!("p {config} --suffix .bak"),
                vec![
                    "p".to_string(),
                    config.clone(),
                    ".bak".to_string(),
                    ".bak".to_string(),
                ],
            ),
        ] {
            assert_eq!(
                copy_destinations(
                    cmd,
                    &crate::security::unresolved::copy_read(cmd, &words(&line)).unwrap()
                ),
                written,
                "{cmd} {line}"
            );
        }
    }
}

/// State required for a destructive command, at its composed repository target.
pub struct DiscardQuery<'a> {
    pub target: Option<Retarget<'a>>,
    pub intent: &'a super::git_discard::Intent,
    /// A literal reading outside ordinary argument expansion needs the
    /// bounded absent-checkout proof, never a live-tree discard inspection.
    pub requires_absence: bool,
}
/// An unreadable or absent state probe is uncertainty, never a clean result.
pub type DiscardLookup<'a> =
    Option<&'a dyn Fn(&DiscardQuery<'_>) -> Result<Option<String>, String>>;

/// Whether `rest` is a proven `git branch --list` invocation whose every
/// argument is a literal listing flag (`--list`, `-a`, `-v`) or a passive
/// pattern operand, with nothing generated, unresolved, or brace-expanded
/// (TSK-1621 AC-22).
fn is_proven_branch_listing(rest: &[String]) -> bool {
    let mut has_list = false;
    let mut operands_only = false;
    for arg in rest {
        if has_substitution(arg) || arg.contains(['$', '`', '{', '}']) {
            return false;
        }
        if !operands_only && (arg == "--" || arg == END_OF_OPTIONS) {
            operands_only = true;
            continue;
        }
        if !operands_only && arg.starts_with('-') {
            match arg.as_str() {
                "--list" => has_list = true,
                "-a" | "-v" => {}
                _ => return false,
            }
        } else if arg.is_empty() {
            return false;
        }
    }
    has_list
}

/// Normalize the destructive forms with the same option parser as other rules.
#[allow(clippy::too_many_lines)] // One explicit arm per supported Git discard operation.
fn discard_intent(
    sub: &str,
    rest: &[String],
    moved: &Moves<'_>,
) -> Result<Option<super::git_discard::Intent>, String> {
    use super::git_discard::Intent;
    if !matches!(
        sub,
        "reset"
            | "restore"
            | "checkout"
            | "switch"
            | "clean"
            | "stash"
            | "branch"
            | "worktree"
            | "update-ref"
    ) {
        return Ok(None);
    }
    if sub == "branch" && is_proven_branch_listing(rest) {
        return Ok(None);
    }
    let no_vars = HashMap::new();
    let vars = moved.vars.unwrap_or(&no_vars);
    let mut operands_only = false;
    let rest: Vec<String> = rest
        .iter()
        .map(|s| {
            if s == "--" || s == END_OF_OPTIONS {
                operands_only = true;
            }
            if operands_only && matches!(sub, "branch" | "switch") {
                Ok(s.clone())
            } else if has_substitution(s) {
                Err("a generated argument can change what would be discarded".into())
            } else {
                expand_word(s, vars)
            }
        })
        .collect::<Result<_, String>>()?;
    let spec = match sub {
        "reset" => &GIT_RESET_OPTIONS,
        "branch" => &GIT_BRANCH_OPTIONS,
        "update-ref" => &GIT_UPDATE_REF_OPTIONS,
        "clean" => &DISCARD_CLEAN_OPTIONS,
        "restore" | "checkout" | "switch" => &DISCARD_RESTORE_OPTIONS,
        _ => &DISCARD_MISC_OPTIONS,
    };
    let parsed = parse_options(&rest, spec);
    if parsed.has_short(&['h']) || parsed.has_long("--help") {
        return Ok(None);
    }
    let paths = || parsed.operands.iter().map(|p| (*p).to_owned()).collect();
    match sub {
        "update-ref" => Ok(parsed.has_short(&['d']).then(|| {
            Intent::ForceDeleteBranches(
                parsed
                    .operands
                    .first()
                    .and_then(|name| name.strip_prefix("refs/heads/"))
                    .map(str::to_owned)
                    .into_iter()
                    .collect(),
            )
        })),
        "reset" => Ok(parsed.has_long("--hard").then_some(Intent::HardReset)),
        "restore" | "checkout" | "switch" => {
            if sub == "restore"
                && (parsed.has_long("--staged") || parsed.has_short(&['S']))
                && !(parsed.has_long("--worktree") || parsed.has_short(&['W']))
            {
                return Ok(None);
            }
            if parsed.has_long("--pathspec-from-file")
                || parsed.has_short(&['p'])
                || parsed.has_long("--patch")
            {
                return Err("pathspec input or interactive restore requires an explicit preview and named paths".into());
            }
            if matches!(sub, "checkout" | "switch")
                && (parsed.has_short(&['f'])
                    || parsed.has_long("--force")
                    || parsed.has_long("--discard-changes"))
            {
                return Ok(Some(Intent::HardReset));
            }
            if sub == "switch"
                || parsed.has_short(&['b', 'B', 'c', 'C'])
                || parsed.has_long("--orphan")
            {
                return Ok(None);
            }
            Ok(Some(
                if sub == "checkout" && !rest.iter().any(|p| p == "--" || p == END_OF_OPTIONS) {
                    Intent::CheckoutPaths(paths())
                } else {
                    Intent::RestorePaths(paths())
                },
            ))
        }
        "clean" => {
            if parsed.has_short(&['n']) || parsed.has_long("--dry-run") {
                return Ok(None);
            }
            // -X removes ignored output only, the accepted AC-2 control.
            if parsed.has_short(&['X']) {
                return Ok(None);
            }
            if parsed.has_short(&['i'])
                || parsed.has_long("--interactive")
                || parsed.has_short(&['e'])
                || parsed.has_long("--exclude")
            {
                return Err("interactive clean or exclusions need a separate dry-run and explicit named paths".into());
            }
            Ok(Some(Intent::CleanNonIgnored {
                paths: paths(),
                directories: parsed.has_short(&['d']),
            }))
        }
        "stash" => Ok(
            matches!(parsed.operands.first().copied(), Some("drop" | "clear"))
                .then_some(Intent::StashDiscard),
        ),
        "branch" => {
            if parsed.has_short(&['r']) || parsed.has_long("--remotes") {
                return Ok(None);
            }
            let force = parsed.has_short(&['D'])
                || ((parsed.has_short(&['d']) || parsed.has_long("--delete"))
                    && (parsed.has_short(&['f']) || parsed.has_long("--force")));
            if force
                && parsed
                    .operands
                    .iter()
                    .any(|s| has_substitution(s) || s.contains('$'))
            {
                return Err(
                    "cannot resolve the branch whose unique work would be discarded".into(),
                );
            }
            Ok(force.then(|| Intent::ForceDeleteBranches(paths())))
        }
        "worktree" => {
            if parsed.operands.first() != Some(&"remove")
                || !(parsed.has_short(&['f']) || parsed.has_long("--force"))
            {
                return Ok(None);
            }
            let path = parsed
                .operands
                .get(1)
                .ok_or("force removal has no resolved worktree path")?;
            Ok(Some(Intent::ForceRemoveWorktree((*path).into())))
        }
        _ => Ok(None),
    }
}

fn discard_violation(level: PolicyLevel, sub: &str, why: &str) -> Violation {
    Violation::new(
        "git.discard_uncommitted",
        level,
        format!("`git {sub}` cannot safely discard local work: {why}"),
        if why == super::git_discard::ABSENT_WORKTREE_RECOVERY {
            crate::remedy::ABSENT_WORKTREE.remedy()
        } else {
            crate::remedy::DISCARD_LOCAL_WORK.remedy()
        },
    )
}

/// Evaluate every target, with that target's own policy. An unavailable lookup
/// refuses destructive commands; it never manufactures an empty repository.
fn check_discard(
    args: &[String],
    sub: &str,
    rest: &[String],
    moved: &Moves<'_>,
    branches: &BranchTracker,
    ctx: &GuardContext<'_>,
    out: &mut Vec<Violation>,
) {
    // The bounded literal spelling keeps quoted dollars and parentheses as
    // path text. Other commands retain the ordinary expansion analysis.
    let literal =
        super::repo::literal_recovery_command(&branches.line).then(|| shell_tokens(&branches.line));
    let parsed = discard_intent(sub, rest, moved);
    let (intent, requires_absence) = match literal.as_deref() {
        Some(words)
            if words.len() == 5 && words[..4] == ["git", "worktree", "remove", "--force"] =>
        {
            let requires_absence = !matches!(&parsed,
                Ok(Some(super::git_discard::Intent::ForceRemoveWorktree(path))) if path == &words[4]);
            (
                Ok(Some(super::git_discard::Intent::ForceRemoveWorktree(
                    words[4].clone(),
                ))),
                requires_absence,
            )
        }
        _ => (parsed, false),
    };
    if matches!(intent, Ok(None)) {
        return;
    }
    let specs = match compose_targets(args, moved) {
        Ok(specs) => specs,
        Err(why) => {
            if ctx.policy.discard_uncommitted.is_active() {
                out.push(discard_violation(ctx.policy.discard_uncommitted, sub, &why));
            }
            return;
        }
    };
    for spec in &specs {
        let target = spec.as_ref().map(|s| Retarget {
            path: &s.path,
            git_dir: s.git_dir,
        });
        let mut unresolved = None;
        let rules = match target {
            None => Cow::Borrowed(ctx.policy),
            Some(target) => {
                if let Some(repo) = lookup(&target, ctx) {
                    repo.policy.map_or(Cow::Borrowed(ctx.policy), Cow::Owned)
                } else {
                    unresolved = Some("target repository or policy is unreadable".to_string());
                    Cow::Borrowed(ctx.policy)
                }
            }
        };
        let level = rules.discard_uncommitted;
        if !level.is_active() {
            continue;
        }
        let result = if let Some(why) = unresolved {
            Err(why)
        } else if branches.discard_state_changed {
            Err("an earlier command may change the tree, stash or refs; run the inspection after that command finishes".into())
        } else if let Some(trigger) = &moved.transport_env {
            Err(format!("cannot verify Git configuration after {trigger}"))
        } else if args
            .iter()
            .take(args.len().saturating_sub(rest.len() + 1))
            .any(|a| {
                a == "--work-tree"
                    || a.starts_with("--work-tree=")
                    || a == "--bare"
                    || a.contains("core.worktree=")
                    || a.contains("core.bare=")
                    || a.contains("include.path=")
                    || a.contains("includeIf.")
            })
        {
            Err("explicit work-tree or bare repository overrides need an unambiguous git -C invocation".into())
        } else {
            match &intent {
                Err(why) => Err(why.clone()),
                Ok(Some(intent)) => ctx
                    .discard_lookup
                    .ok_or_else(|| "repository-state lookup is unavailable".to_string())
                    .and_then(|probe| {
                        probe(&DiscardQuery {
                            target,
                            intent,
                            requires_absence,
                        })
                    }),
                Ok(None) => Ok(None),
            }
        };
        let why = match result {
            Ok(None) => continue,
            Ok(Some(why)) | Err(why) => why,
        };
        let violation = discard_violation(level, sub, &why);
        if !out.iter().any(|v| {
            v.rule == violation.rule && v.level == violation.level && v.message == violation.message
        }) {
            out.push(violation);
        }
    }
}

/// A pre-call snapshot cannot describe changes made by earlier commands in
/// this same shell call. Only obvious read-only operations preserve the proof.
fn may_change_discard_state(segment: &str) -> bool {
    let mut words = command_argv(segment);
    strip_reserved_words(&mut words);
    let mut tokens = shell_tokens(segment);
    strip_reserved_words(&mut tokens);
    if words.len() != tokens.len() {
        return true;
    }
    let Some((program, args)) = strip_launchers(&words) else {
        return false;
    };
    let name = basename(program);
    // expand_commands emits these bodies separately, in execution order.
    if (is_shell(name) && shell_c_argument(args).is_some()) || name == "eval" {
        return false;
    }
    if name == "git" {
        return git_subcommand(args).is_none_or(|(sub, rest)| !discard_readonly_git(sub, rest));
    }
    !matches!(
        name,
        "cd" | "pushd"
            | "popd"
            | "pwd"
            | "true"
            | "false"
            | ":"
            | "echo"
            | "printf"
            | "cat"
            | "grep"
            | "rg"
            | "ls"
    )
}
fn discard_readonly_git(sub: &str, rest: &[String]) -> bool {
    matches!(
        sub,
        "status"
            | "diff"
            | "log"
            | "show"
            | "rev-parse"
            | "ls-files"
            | "ls-tree"
            | "merge-base"
            | "for-each-ref"
            | "show-ref"
            | "cat-file"
            | "check-ignore"
            | "help"
            | "version"
    ) && !rest
        .iter()
        .any(|p| p == "--output" || p.starts_with("--output="))
}

const DISCARD_RESTORE_OPTIONS: OptionSpec = OptionSpec {
    short: &[
        ('s', Arity::Value),
        ('b', Arity::Value),
        ('B', Arity::Value),
        ('c', Arity::Value),
        ('C', Arity::Value),
    ],
    long: &[
        ("--source", Arity::Value),
        ("--pathspec-from-file", Arity::Value),
        ("--pathspec-file-nul", Arity::Flag),
        ("--orphan", Arity::Value),
        ("--conflict", Arity::Value),
        ("--track", Arity::AttachedValue),
        ("--force", Arity::Flag),
        ("--discard-changes", Arity::Flag),
        ("--patch", Arity::Flag),
        ("--staged", Arity::Flag),
        ("--worktree", Arity::Flag),
        ("--detach", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--help", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};
const DISCARD_CLEAN_OPTIONS: OptionSpec = OptionSpec {
    short: &[('e', Arity::Value)],
    long: &[
        ("--exclude", Arity::Value),
        ("--force", Arity::Flag),
        ("--dry-run", Arity::Flag),
        ("--interactive", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--help", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};
const DISCARD_MISC_OPTIONS: OptionSpec = OptionSpec {
    short: &[],
    long: &[
        ("--force", Arity::Flag),
        ("--quiet", Arity::Flag),
        ("--help", Arity::Flag),
        (END_OF_OPTIONS, Arity::Flag),
    ],
    git_style: true,
};

#[cfg(test)]
mod discard_integration_tests {
    use super::owned_fixture::evaluate;
    use super::*;
    use std::path::Path;

    fn context<'a>(policy: &'a GitPolicy, probe: DiscardLookup<'a>) -> GuardContext<'a> {
        GuardContext {
            policy,
            current_branch: "task/local",
            integrate_token: false,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: probe,
            root_checkout: None,
        }
    }
    fn discard_only(command: &str, ctx: &GuardContext<'_>) -> Vec<Violation> {
        evaluate(command, ctx)
            .into_iter()
            .filter(|v| v.rule == "git.discard_uncommitted")
            .collect()
    }
    #[test]
    fn parser_recognizes_the_destructive_forms_and_preserves_controls() {
        let policy = GitPolicy::default();
        let dirty = |_: &DiscardQuery<'_>| Ok(Some("fixture local work".into()));
        let ctx = context(&policy, Some(&dirty));
        for command in [
            "git reset --hard",
            "git reset --har",
            "git checkout -- .",
            "git restore .",
            "git restore --source HEAD src",
            "git checkout -f task/other",
            "git switch --discard-changes task/other",
            "git stash drop",
            "git stash clear",
            "git clean -fd",
            "git clean -df",
            "git branch -D task/old",
            "git branch -df task/old",
            "git branch --delete --force task/old",
            "git worktree remove -f sibling",
            "git worktree remove --forc sibling",
            "bash -lc 'git reset --hard'",
            "command git reset --hard",
        ] {
            assert!(!discard_only(command, &ctx).is_empty(), "{command}");
        }
        for command in [
            "git reset --soft HEAD~1",
            "git clean -nd",
            "git clean --dry-run",
            "git clean -fdX target/",
            "git stash pop",
            "git stash list",
            "git worktree list",
            "git branch -r -D origin/task/old",
            "git restore --help",
        ] {
            assert!(discard_only(command, &ctx).is_empty(), "{command}");
        }
    }
    #[test]
    fn absent_or_unreadable_state_does_not_prove_safety() {
        let policy = GitPolicy::default();
        let ctx = context(&policy, None);
        assert!(discard_only("git reset --hard", &ctx)[0]
            .message
            .contains("lookup is unavailable"));
        let unreadable = |_: &DiscardQuery<'_>| Err("status failed".into());
        let ctx = context(&policy, Some(&unreadable));
        assert!(discard_only("git reset --hard", &ctx)[0]
            .message
            .contains("status failed"));
    }
    #[test]
    fn an_earlier_mutation_invalidates_clean_snapshot_proof() {
        let policy = GitPolicy::default();
        let clean = |_: &DiscardQuery<'_>| Ok(None);
        let ctx = context(&policy, Some(&clean));
        for command in [
            "printf changed > src/a && git reset --hard",
            "touch notes; git clean -fd",
            "git commit -m update && git branch -D task/old",
            "git stash push && git stash clear",
            "bash -lc 'touch notes; git clean -fd'",
        ] {
            let found = discard_only(command, &ctx);
            assert!(
                found.iter().any(|v| v.message.contains("earlier command")),
                "{command}: {found:?}"
            );
        }
        for command in [
            "git status && git reset --hard",
            "echo inspecting && git reset --hard",
            "git clean -fdX target/",
        ] {
            assert!(discard_only(command, &ctx).is_empty(), "{command}");
        }
    }
    #[test]
    fn discard_uncertainty_is_protected_on_feature_branches() {
        let policy = GitPolicy::default();
        let clean = |_: &DiscardQuery<'_>| Ok(None);
        let ctx = context(&policy, Some(&clean));
        for command in [
            "git reset \"$(printf -- --hard)\"",
            "git restore \"$UNKNOWN\"",
            "git clean --exclude=keep -fd",
        ] {
            assert!(!discard_only(command, &ctx).is_empty(), "{command}");
        }
        // The paths a restore reads from a file may be enforcement files, so
        // the write check refuses it first (TSK-1002 Fable review 15).
        assert!(!evaluate("git restore --pathspec-from-file=paths", &ctx).is_empty());
    }
    #[test]
    fn configured_relief_keeps_warn_and_off_semantics() {
        let mut policy = GitPolicy {
            discard_uncommitted: PolicyLevel::Warn,
            ..GitPolicy::default()
        };
        let ctx = context(&policy, None);
        let found = discard_only("git reset --hard", &ctx);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].level, PolicyLevel::Warn);
        policy.discard_uncommitted = PolicyLevel::Off;
        assert!(discard_only("git reset --hard", &context(&policy, None)).is_empty());
    }
    // All mutations below are fixture setup in newly created temp repositories.
    fn fixture() -> (tempfile::TempDir, git2::Repository) {
        let temp = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(temp.path()).unwrap();
        repo.set_head("refs/heads/task/local").unwrap();
        std::fs::create_dir(temp.path().join("src")).unwrap();
        std::fs::write(temp.path().join("src/a"), "tracked\n").unwrap();
        std::fs::write(temp.path().join(".gitignore"), "target/\n").unwrap();
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let oid = index.write_tree().unwrap();
        let sig = git2::Signature::now("Test", "test@example.invalid").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "test: fixture",
            &repo.find_tree(oid).unwrap(),
            &[],
        )
        .unwrap();
        (temp, repo)
    }
    fn actual(cwd: &Path, command: &str) -> Vec<Violation> {
        let policy = GitPolicy::default();
        let common = git2::Repository::discover(cwd)
            .unwrap()
            .commondir()
            .to_path_buf();
        let target = |s: &Retarget<'_>| read_target(cwd, Some(&common), s);
        let probe =
            |q: &DiscardQuery<'_>| super::super::git_discard::inspect(cwd, q.target, q.intent);
        let alias = |q: &AliasQuery<'_>| read_alias(cwd, q);
        let mut ctx = context(&policy, Some(&probe));
        ctx.dir_target_lookup = Some(&target);
        ctx.alias_lookup = Some(&alias);
        discard_only(command, &ctx)
    }

    #[test]
    fn f12_branch_operands_after_separator_are_not_options() {
        let (temp, _repo) = fixture();
        for command in [r#"git branch -d -- "$name""#, r#"git switch -- "$BRANCH""#] {
            assert!(actual(temp.path(), command).is_empty(), "{command}");
        }
        for command in [
            r#"git branch -d "$name""#,
            r#"git switch "$BRANCH""#,
            r#"git branch -D -- "$name""#,
        ] {
            assert!(!actual(temp.path(), command).is_empty(), "{command}");
        }
    }

    #[test]
    fn f13_unstage_keeps_worktree_changes() {
        let (temp, _repo) = fixture();
        std::fs::write(temp.path().join("src/a"), "dirty").unwrap();
        assert!(actual(temp.path(), "git restore --staged .").is_empty());
        assert!(actual(temp.path(), "git restore -S .").is_empty());
        assert!(!actual(temp.path(), "git restore --staged --worktree .").is_empty());
    }

    #[test]
    fn real_dirty_clean_file_restore_and_alias_pairs() {
        let (temp, repo) = fixture();
        assert!(actual(temp.path(), "git reset --hard").is_empty());
        std::fs::write(temp.path().join("src/a"), "dirty\n").unwrap();
        for command in ["git reset --hard", "git checkout -- .", "git restore src"] {
            assert!(!actual(temp.path(), command).is_empty(), "{command}");
        }
        assert!(actual(temp.path(), "git restore src/a").is_empty());
        assert!(!actual(&temp.path().join("src"), "git restore .").is_empty());
        repo.config()
            .unwrap()
            .set_str("alias.wipe", "reset --hard")
            .unwrap();
        assert!(!actual(temp.path(), "git wipe").is_empty());
        std::fs::remove_dir_all(temp.path().join("src")).unwrap();
        assert!(!actual(temp.path(), "git restore src").is_empty());
    }
    #[test]
    fn retargets_use_actual_tree_and_foreign_policy() {
        let (first, _repo) = fixture();
        let (second, _other) = fixture();
        std::fs::write(second.path().join("src/a"), "dirty\n").unwrap();
        for command in [
            format!("git -C '{}' reset --hard", second.path().display()),
            format!("cd '{}' && git reset --hard", second.path().display()),
        ] {
            assert!(!actual(first.path(), &command).is_empty(), "{command}");
        }
        std::fs::create_dir(second.path().join(".codeflow")).unwrap();
        std::fs::write(
            second.path().join(".codeflow/policy.json"),
            r#"{"schema_version":1,"git":{"discard_uncommitted":"off"}}"#,
        )
        .unwrap();
        // Uncommitted local policy cannot relax the committed authority.
        assert!(!actual(
            first.path(),
            &format!("git -C '{}' reset --hard", second.path().display())
        )
        .is_empty());
    }
}

/// TSK-290 (issue 147): the guard reads a `sed` script by sed's grammar. A
/// letter `w` is a write command only in command position, so a read-only
/// script that holds the letter elsewhere passes, a script is never read as
/// a path, and the writes `sed` really makes stay refused.
#[cfg(test)]
mod sed_grammar_tests {
    use super::*;

    /// The first command of issue 147: prints a section of a file.
    const ISSUE_PRINT: &str =
        "sed -n '/^### sathyassn\\/codeflow#94/,/^### sathyassn\\/codeflow#121/p' file.md";
    /// The second command of issue 147: a BSD in-place edit of a notes file.
    const ISSUE_EDIT: &str =
        "sed -i '' 's/  - The operator re-trusts x/  - With the operator x/' RELEASE-PLAN.md";

    /// A repository with enforcement files and ordinary notes.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        git2::Repository::init(&root).unwrap();
        std::fs::create_dir_all(root.join(".codeflow")).unwrap();
        std::fs::write(root.join(".codeflow/policy.json"), "{}\n").unwrap();
        std::fs::write(root.join("file.md"), "### sathyassn/codeflow#94\nbody\n").unwrap();
        std::fs::write(
            root.join("RELEASE-PLAN.md"),
            "  - The operator re-trusts x\n",
        )
        .unwrap();
        (dir, root)
    }

    fn judged(command: &str, root: &Path) -> Vec<Violation> {
        let policy = GitPolicy::default();
        let context = GuardContext {
            policy: &policy,
            current_branch: "task/local",
            integrate_token: false,
            pr_base_lookup: None,
            dir_target_lookup: None,
            alias_lookup: None,
            branch_lookup: None,
            discard_lookup: Some(&|_| Ok(None)),
            root_checkout: None,
        };
        evaluate_report_at(command, &context, root).violations
    }

    fn refused(command: &str, root: &Path) -> bool {
        judged(command, root)
            .iter()
            .any(|v| v.level == PolicyLevel::Block && v.rule == "git.hook_integrity")
    }

    fn assert_allowed(commands: &[&str], root: &Path) {
        let wrong: Vec<String> = commands
            .iter()
            .filter(|c| !judged(c, root).is_empty())
            .map(|c| format!("{c}: {:?}", judged(c, root)))
            .collect();
        assert!(wrong.is_empty(), "should allow:\n{}", wrong.join("\n"));
    }

    fn assert_refused(commands: &[&str], root: &Path) {
        let wrong: Vec<&&str> = commands.iter().filter(|c| !refused(c, root)).collect();
        assert!(wrong.is_empty(), "should refuse: {wrong:?}");
    }

    #[test]
    fn both_commands_of_issue_147_are_allowed() {
        let (_dir, root) = project();
        assert_allowed(&[ISSUE_PRINT, ISSUE_EDIT], &root);
    }

    #[test]
    fn a_w_in_an_address_pattern_is_allowed() {
        let (_dir, root) = project();
        assert_allowed(
            &[
                "sed -n '/swap #1/p' file.md",
                "sed -n '/a\\/w#/p' file.md",
                "sed -n '\\,show/w#,p' file.md",
                "sed -n '/w#/,/W#/p' file.md",
                "sed -n '/w#/{p;d}' file.md",
                "sed -n -e '/w#/p' -e '$p' file.md",
            ],
            &root,
        );
    }

    #[test]
    fn a_w_in_an_s_pattern_or_replacement_is_allowed() {
        let (_dir, root) = project();
        assert_allowed(
            &[
                "sed 's/w#/W/g' file.md",
                "sed 's/what #1/where/' file.md",
                "sed -e 's/a/with w#/' file.md",
                "sed -i '' 's/w#/W/' RELEASE-PLAN.md",
                "sed -i.bak 's/w#/W/' RELEASE-PLAN.md",
                "sed -i 's/w#/W/' RELEASE-PLAN.md",
            ],
            &root,
        );
    }

    #[test]
    fn a_w_in_y_text_label_or_file_name_it_reads_is_allowed() {
        let (_dir, root) = project();
        assert_allowed(
            &[
                "sed 'y/w#/W#/' file.md",
                "sed '1a\\\nwrite #1' file.md",
                "sed '1i\\\nwrite #1' file.md",
                "sed '$c\\\nwritten #1' file.md",
                "sed '1a write #1' file.md",
                "sed ':swap#;N;b swap#' file.md",
                "sed 'r network#.txt' file.md",
                "sed 'R network#.txt' file.md",
            ],
            &root,
        );
    }

    #[test]
    fn a_write_to_an_enforcement_path_stays_refused() {
        let (_dir, root) = project();
        assert_refused(
            &[
                "sed -n 'w .codeflow/policy.json' file.md",
                "sed -n 'W .codeflow/policy.json' file.md",
                "sed -n '1w .codeflow/policy.json' file.md",
                "sed -n '/x/w .codeflow/policy.json' file.md",
                "sed -n '/x/!w .codeflow/policy.json' file.md",
                "sed -n '1,3 w .codeflow/policy.json' file.md",
                "sed -n 'p;w .codeflow/policy.json' file.md",
                "sed -n '/w/{p;w .codeflow/policy.json\n}' file.md",
                "sed -n '/w/w .codeflow/policy.json' file.md",
                "sed -n 's/a/b/w .codeflow/policy.json' file.md",
                "sed -n 's/w/w/gw .codeflow/policy.json' file.md",
                "sed -n -e p -e 'w .codeflow/policy.json' file.md",
                "sed -n --expression='w .codeflow/policy.json' file.md",
                "sed -n '1a text\nw .codeflow/policy.json' file.md",
                "sed -n 'y/a/b/;w .codeflow/policy.json' file.md",
                "sed -n '1{w .codeflow/policy.json\n}' file.md",
            ],
            &root,
        );
    }

    #[test]
    fn an_in_place_edit_of_an_enforcement_file_stays_refused() {
        let (_dir, root) = project();
        assert_refused(
            &[
                "sed -i 's/a/b/' .codeflow/policy.json",
                "sed -i '' 's/w/W/' .codeflow/policy.json",
                "sed -i.bak 's/a/b/' .codeflow/policy.json",
                "sed --in-place 's/a/b/' .codeflow/policy.json",
            ],
            &root,
        );
    }

    #[test]
    fn a_script_file_that_writes_an_enforcement_path_stays_refused() {
        let (_dir, root) = project();
        std::fs::write(root.join("bad.sed"), "p\nw .codeflow/policy.json\n").unwrap();
        std::fs::write(root.join("good.sed"), "/swap/p\ns/w/W/\n1a\\\nwrite it\n").unwrap();
        assert_refused(
            &["sed -n -f bad.sed file.md", "sed -nf bad.sed file.md"],
            &root,
        );
        assert_allowed(
            &["sed -n -f good.sed file.md", "sed -f good.sed file.md"],
            &root,
        );
    }

    #[test]
    fn a_form_the_reader_does_not_model_is_unproven() {
        let (_dir, root) = project();
        // The reader cannot parse `zz`, so the old text reading applies to
        // that script: refused when a name it finds reaches an integrity
        // path, allowed otherwise.
        assert_refused(&["sed -n 'zz w .codeflow/policy.json' file.md"], &root);
        assert_allowed(&["sed -n 'zz w notes.md' file.md"], &root);
        assert!(crate::security::sed_script::read_script("zz w notes.md")
            .unmodelled
            .is_some());
    }

    #[test]
    fn the_refusal_names_the_command_that_ran() {
        let (_dir, root) = project();
        let message = |command: &str| {
            judged(command, &root)
                .iter()
                .map(|v| v.message.clone())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let ran = message("cd .codeflow && sed -n 'e printf x > policy.json' file.md");
        assert!(ran.contains("a command a `sed` script runs"), "{ran}");
        assert!(!ran.contains("`w` command"), "{ran}");
        let ran = message("cd .codeflow && sed -n 's/a/printf x > policy.json/e' file.md");
        assert!(ran.contains("a command a `sed` script runs"), "{ran}");
        let wrote = message("cd .codeflow && sed -n 'w policy.json' file.md");
        assert!(wrote.contains("`w` command or backup writes"), "{wrote}");
    }

    /// GNU `sed` decodes escapes in that command text before it runs it, by
    /// buffer type: `\\` is one backslash and an unknown escape loses its
    /// backslash in an `e` command, so `\"`, `\'`, `\;` and a backtick
    /// become shell syntax (TSK-290 review rounds 2 and 3).
    #[test]
    fn a_command_sed_runs_is_read_after_gnu_decodes_its_escapes() {
        let (_dir, root) = project();
        assert_refused(
            &[
                r"cd .codeflow && sed -n 'e printf x > \x70olicy.json' file.md",
                r"cd .codeflow && sed -n 's/a/printf x > \x70olicy.json/e' file.md",
                r#"cd "$d" && sed -n 'e printf x > \x70olicy.json' file.md"#,
                r"cd .codeflow && sed -n 'e printf x > \o160olicy.json' file.md",
                r"cd .codeflow && sed -n 'e printf x > \d112olicy.json' file.md",
                r"cd .codeflow && sed -n 's/a/printf x > \d112olicy.json/e' file.md",
                r#"cd "$d" && sed -n 's/a/printf x > \d112olicy.json/e' file.md"#,
                r"cd .codeflow && sed -n 's/a/printf x > \x70olicy.json/ge' file.md",
                // Round 3: an `e` command is decoded as `TEXT_BUFFER`.
                r"cd .codeflow && sed -n 'e printf x > \\policy.json' file.md",
                r#"cd "$d" && sed -n 'e printf x > \\policy.json' file.md"#,
                r"cd .codeflow && sed -n 'e printf x > \\\policy.json' file.md",
                r"cd .codeflow && sed -n 'e printf x > \\\x70olicy.json' file.md",
                r#"cd .codeflow && sed -n "e printf x > pol\\'icy\\'.json" file.md"#,
                r#"cd .codeflow && sed -n 'e printf x > pol\"icy\".json' file.md"#,
                r"cd .codeflow && sed -n 'e printf x > policy.json\;true' file.md",
                r"cd .codeflow && sed -n 'e printf x > \`echo policy.json\`' file.md",
                r"cd .codeflow && sed -n 's/a/printf x > policy.json\c/e' file.md",
            ],
            &root,
        );
        assert_allowed(
            &[
                r#"cd "$d" && sed -n 'e echo hi' file.md"#,
                r"cd .codeflow && sed -n 'e echo hi' file.md",
                r"cd .codeflow && sed -n 'e printf x > notes.md' file.md",
            ],
            &root,
        );
    }

    /// A command that is not plain words after decoding is not modelled, so
    /// it is refused wherever it could write an enforcement file (TSK-290
    /// review round 3). This stops the chase of escape spellings.
    #[test]
    fn a_command_that_is_not_plain_words_is_refused_where_it_could_write() {
        let (_dir, root) = project();
        assert_refused(
            &[
                r#"cd .codeflow && sed -n 'e printf x > "$(printf policy).json"' file.md"#,
                r#"cd "$d" && sed -n 'e printf x > "$(printf policy).json"' file.md"#,
                r#"sed -n 'e printf x > "$(printf .codeflow/policy).json"' file.md"#,
                r"cd .codeflow && sed -n 's/a/printf x > $(printf policy).json/e' file.md",
                "cd .codeflow && sed -n 'e f=policy.json; printf x > $f' file.md",
                // The replacement decodes to text with a backslash, a
                // semicolon or a backtick: not plain words.
                r"cd .codeflow && sed -n 's/a/printf x > \\policy.json/e' file.md",
                r"cd .codeflow && sed -n 's/a/printf x > policy.json\;true/e' file.md",
                r"cd .codeflow && sed -n 's/a/printf x > \`echo policy.json\`/e' file.md",
            ],
            &root,
        );
        assert_allowed(
            &[
                "cd .codeflow && sed -n 'e echo hi' file.md",
                "cd \"$d\" && sed -n 's/a/echo hi/e' file.md",
                "sed -n 'e printf x > notes.md' file.md",
                "sed -n 'e ls | wc -l' file.md",
                // The same text is data when nothing runs it.
                "cd \"$d\" && sed -n 's/a/printf \"$x\" \\\\ ;/' file.md",
            ],
            &root,
        );
    }

    /// A command `e` or `s///e` runs is judged as the guard judges a nested
    /// shell body (`sh -c '...'`) in the directory sed runs in, so every
    /// writer check applies, a program option included (TSK-290 review
    /// round 4).
    #[test]
    fn a_command_sed_runs_is_judged_as_a_nested_shell_body() {
        let (_dir, root) = project();
        assert_refused(
            &[
                "cd .codeflow && sed -n 'e dd if=/dev/null of=policy.json' file.md",
                "cd \"$d\" && sed -n 'e dd if=/dev/null of=policy.json' file.md",
                "cd .codeflow && sed -n 's,a,dd if=/dev/null of=policy.json,e' file.md",
                "cd .codeflow && sed -n 'e curl -opolicy.json file:///etc/hosts' file.md",
                "cd .codeflow && sed -n 'e wget -Opolicy.json file:///etc/hosts' file.md",
                "cd .codeflow && sed -n 'e curl --output policy.json file:///etc/hosts' file.md",
                "cd .codeflow && sed -n 'e cp notes.md policy.json' file.md",
                "cd .codeflow && sed -n 'e tee policy.json' file.md",
                "sed -n 'e dd if=/dev/null of=.codeflow/policy.json' file.md",
            ],
            &root,
        );
        assert_allowed(
            &[
                "cd .codeflow && sed -n 'e echo hi' file.md",
                "cd .codeflow && sed -n 'e printf x > notes.md' file.md",
                "cd .codeflow && sed -n 'e ls | wc -l' file.md",
                "cd \"$d\" && sed -n 'e dd if=/dev/null of=notes.md' file.md",
                "sed -n 'e curl -onotes.md file:///etc/hosts' file.md",
            ],
            &root,
        );
    }

    /// The commands of a `-f` or `--file` script are judged as an inline
    /// `e` command is (TSK-290 review round 5).
    #[test]
    fn a_command_in_a_script_file_is_judged_as_a_nested_shell_body() {
        let (_dir, root) = project();
        let write = |name: &str, text: &str| {
            std::fs::write(root.join(".codeflow").join(name), text).unwrap();
            std::fs::write(root.join(name), text).unwrap();
        };
        write("run-dd.sed", "e dd if=/dev/null of=policy.json\n");
        write("run-curl.sed", "e curl -opolicy.json file:///etc/hosts\n");
        write("run-s.sed", "s,a,dd if=/dev/null of=policy.json,e\n");
        write("run-ok.sed", "e echo hi\n");
        write("run-notes.sed", "e printf x > notes.md\n");
        // A script that runs `sed` on itself ends at the nesting limit.
        write("loop.sed", "e sed -n -f loop.sed file.md\n");
        let absolute = root.join(".codeflow/run-dd.sed");
        let absolute = absolute.display();
        let refused = [
            "cd .codeflow && sed -n -f run-dd.sed file.md".to_string(),
            "cd .codeflow && sed -n -f run-curl.sed file.md".to_string(),
            "cd .codeflow && sed -n --file=run-dd.sed file.md".to_string(),
            "cd .codeflow && sed -n -e 'e echo hi' -f run-dd.sed file.md".to_string(),
            "cd .codeflow && sed -n -f run-ok.sed -f run-dd.sed file.md".to_string(),
            "cd .codeflow && sed -n -s -f run-s.sed file.md".to_string(),
            format!("cd .codeflow && sed -n -f {absolute} file.md"),
            format!("cd \"$d\" && sed -n -f {absolute} file.md"),
            "cd .codeflow && sed -n -f run-missing.sed file.md".to_string(),
            "cd .codeflow && sed -n -f loop.sed file.md".to_string(),
        ];
        let refused: Vec<&str> = refused.iter().map(String::as_str).collect();
        assert_refused(&refused, &root);
        assert_allowed(
            &[
                "cd .codeflow && sed -n -f run-ok.sed file.md",
                "cd .codeflow && sed -n -f run-notes.sed file.md",
                "sed -n -f run-ok.sed -f run-notes.sed file.md",
            ],
            &root,
        );
    }

    /// Every source of script text reaches the nested-body path: `-e`,
    /// `--expression`, a bare first argument, `-s` and repeated `-e`.
    #[test]
    fn every_source_of_sed_script_text_reaches_the_nested_body() {
        let (_dir, root) = project();
        let script = "e dd if=/dev/null of=policy.json";
        assert_refused(
            &[
                &format!("cd .codeflow && sed -n '{script}' file.md"),
                &format!("cd .codeflow && sed -n -e '{script}' file.md"),
                &format!("cd .codeflow && sed -n -e p -e '{script}' file.md"),
                &format!("cd .codeflow && sed -n --expression='{script}' file.md"),
                &format!("cd .codeflow && sed -n --expression '{script}' file.md"),
                &format!("cd .codeflow && sed -s -n '{script}' file.md"),
                &format!("cd .codeflow && sed -ne '{script}' file.md"),
                &format!("cd .codeflow && sed --posix -n '{script}' file.md"),
                &format!("cd .codeflow && sed -n -E '{script}' file.md"),
                &format!("cd .codeflow && sed -n '{script}' file.md file2.md"),
                &format!("cd .codeflow && sed -i.bak '{script}' notes.md"),
            ],
            &root,
        );
    }

    /// GNU `e` and the `e` flag of `s` run a shell command, so the words of
    /// that command can write a short enforcement name (`policy.json`) from
    /// the directory the command runs in. v3.1.0 refused the unknown-directory
    /// forms because it read every script word as a possible name.
    #[test]
    fn a_command_sed_runs_can_name_an_enforcement_file() {
        let (_dir, root) = project();
        assert_refused(
            &[
                "cd \"$d\" && sed -n 'e printf x > policy.json' file.md",
                "cd \"$d\" && sed -n 's/.*/printf x > policy.json/e' file.md",
                "cd \"$d\" && sed -n 's/.*/printf x > policy.json/ge' file.md",
                "cd .codeflow && sed -n 'e printf x > policy.json' file.md",
                "cd .codeflow && sed -n 's/.*/printf x > policy.json/e' file.md",
                "cd .codeflow && sed -n '1e printf x > \"policy.json\"' file.md",
                "sed -n 'e printf x > .codeflow/policy.json' file.md",
                "sed -n 's,.*,printf x > .codeflow/policy.json,e' file.md",
            ],
            &root,
        );
        assert_allowed(
            &[
                "cd \"$d\" && sed -n 'e echo hi' file.md",
                "cd \"$d\" && sed -n 's/a/echo hi/e' file.md",
                "cd \"$d\" && sed -n 's/e/echo hi/' file.md",
                "cd .codeflow && sed -n 'e echo hi' file.md",
                "sed -n 'e printf x > notes.md' file.md",
                "sed -n 's/a/echo w/e' file.md",
            ],
            &root,
        );
    }

    #[test]
    fn a_script_run_from_an_unknown_directory_is_not_read_as_a_path() {
        let (_dir, root) = project();
        assert_allowed(
            &[
                &format!("cd \"$d\" && {ISSUE_PRINT}"),
                "cd \"$d\" && sed -n '/w#/p' file.md",
                "cd \"$d\" && sed 's/(a)/w#/' file.md",
                "cd \"$d\" && sed -n '$p' file.md",
                "cd \"$d\" && sed -n 'p' policy.json",
            ],
            &root,
        );
        assert_refused(
            &[
                "cd \"$d\" && sed -n 'w policy.json' file.md",
                "cd \"$d\" && sed -n '/x/w .codeflow/policy.json' file.md",
                "cd \"$d\" && sed -n 's/a/b/w policy.json' file.md",
                "cd \"$d\" && sed -i 's/a/b/' policy.json",
                "cd \"$d\" && sed -i '' 's/a/b/' policy.json",
            ],
            &root,
        );
    }

    /// Issue 147's second refusal named a path made of the script text. A
    /// script word is read as a pattern for paths when the guard looks for
    /// what a shell-filled word could name, and a directory the guard cannot
    /// list under the first component made it unreadable.
    #[cfg(unix)]
    #[test]
    fn a_script_is_not_read_as_a_pattern_for_paths() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, root) = project();
        let locked = root.join("s");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&locked).is_ok();
        let commands = [
            "sed 's/x*$//' file.md",
            "sed -n -e 's/x*$//' -e p file.md",
            "sed -n 's/x*$//' \"$f\"",
            "sed -e 's/x*$//' < file.md",
        ];
        let wrong: Vec<String> = commands
            .iter()
            .filter(|c| !judged(c, &root).is_empty())
            .map(|c| format!("{c}: {:?}", judged(c, &root)))
            .collect();
        // A variable's value can come from the line, so a script text in
        // double quotes with a variable still counts as a word to read.
        let named = judged("p='w .codeflow/policy.json'; sed -n \"$p\" file.md", &root);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            return; // a user that reads any directory cannot make one unreadable
        }
        assert!(wrong.is_empty(), "should allow:\n{}", wrong.join("\n"));
        assert!(
            named.iter().any(|v| v.rule == "git.hook_integrity"),
            "{named:?}"
        );
    }

    #[test]
    fn the_backup_an_in_place_edit_writes_is_still_judged() {
        let (_dir, root) = project();
        assert_refused(
            &[
                "sed -i.json 's/a/b/' .codeflow/policy",
                "sed -i '*.json' 's/a/b/' .codeflow/policy",
            ],
            &root,
        );
    }

    #[test]
    fn tsk_1621_ac1_to_ac4_hook_integrity_free_text_and_controls() {
        let (_dir, root) = project();
        let _repo = git2::Repository::init(&root).unwrap();
        std::fs::create_dir_all(root.join(".dev")).unwrap();
        std::fs::write(root.join("install-kit.sh"), "REMOTE_URL=old\n").unwrap();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        std::fs::write(root.join(".git/hooks/pre-commit"), "#!/bin/sh\n").unwrap();
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(root.join(".claude/settings.json"), "{}\n").unwrap();
        // >4096 entries in root to exercise the glob entry limit.
        let many = root.join("many");
        std::fs::create_dir_all(&many).unwrap();
        for i in 0..4100 {
            std::fs::write(many.join(format!("f{i}")), "").unwrap();
        }

        // AC-1: cp + sed -i (GNU and BSD) on a rehearsal copy under .dev/.
        assert_allowed(
            &[
                "cp install-kit.sh .dev/install-kit.sh && sed -i 's/^REMOTE_URL=.*/REMOTE_URL=x/' .dev/install-kit.sh",
                "cp install-kit.sh .dev/install-kit.sh && sed -i '' 's/^REMOTE_URL=.*/REMOTE_URL=x/' .dev/install-kit.sh",
            ],
            &root,
        );

        // AC-2: chmod 0640 on a script + bash -n + hash + running it + echo of quoted text with parens.
        assert_allowed(
            &[
                "script=.dev/rehearsal.sh; chmod 0640 \"$script\" && bash -n \"$script\" && shasum \"$script\" && bash \"$script\" && echo \"== rehearsal of the refusal (agent session)\"",
            ],
            &root,
        );

        // AC-3: pipeline redirect into new file under absent and present .dev folder.
        assert_allowed(
            &[
                "orca terminal read t1 | grep ok > .dev/handoff/owner-kit/review/verdict.txt",
                "name=verdict; orca terminal read t1 | grep ok > .dev/handoff/owner-kit/review/$name.txt",
            ],
            &root,
        );
        std::fs::create_dir_all(root.join(".dev/handoff/owner-kit/review")).unwrap();
        assert_allowed(
            &["orca terminal read t1 | grep ok > .dev/handoff/owner-kit/review/verdict.txt"],
            &root,
        );
        // Control for AC-3: shell-filled leaf under absent enforcement subdir stays refused.
        assert_refused(&["echo hi > .codeflow/newdir/$unknown.txt"], &root);

        // AC-4: real writes to enforcement paths stay refused across every spelling.
        let repo_name = root.file_name().unwrap().to_str().unwrap();
        let rel_policy = format!("../{repo_name}/.codeflow/policy.json");
        assert_refused(
            &[
                "cp install-kit.sh .codeflow/policy.json",
                "cp install-kit.sh .git/hooks/pre-commit",
                "cp install-kit.sh .claude/settings.json",
                "chmod 0644 .codeflow/policy.json",
                "chmod 0644 .git/hooks/pre-commit",
                "chmod 0644 .claude/settings.json",
                "sed -i 's/a/b/' .codeflow/policy.json",
                "sed -i '' 's/a/b/' .git/hooks/pre-commit",
                "sed -i 's/a/b/' .claude/settings.json",
                "echo x > .codeflow/policy.json",
                "echo x > .git/hooks/pre-commit",
                "echo x > .claude/settings.json",
                "cp install-kit.sh \".codeflow\"/policy.json",
                &format!("cp install-kit.sh {rel_policy}"),
                "echo x > ./.git/hooks/x",
                "cp install-kit.sh .codeflow/pol*",
                "p=.codeflow/policy.json; cp install-kit.sh \"$p\"",
                // R1 L4 controls: quoted glob inside nested shell strings must stay refused.
                "bash -c 'cp install-kit.sh .codeflow/pol*'",
                "eval \"cp install-kit.sh .codeflow/pol*\"",
                "echo a | xargs sh -c 'cp install-kit.sh .codeflow/pol*'",
            ],
            &root,
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(".codeflow"), root.join("cf-link")).unwrap();
            assert_refused(&["cp install-kit.sh cf-link/policy.json"], &root);
            // Control for AC-3: parent traversal `..` in an absent tail under a symlinked
            // enforcement directory must fail closed.
            assert_refused(&["echo hi > cf-link/absent/../$unknown.txt"], &root);
            assert!(
                in_enforcement_dir(&root.join("cf-link/absent/..")).is_err(),
                "absent tail ending in `..` must fail closed"
            );
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn tsk_1621_ac8_ac9_ac16_ac17_policy_authority_heredocs_and_controls() {
        let (_dir, root) = project();
        let scratch = tempfile::tempdir().unwrap();
        let scratch_dir = scratch.path();
        let draft = scratch_dir.join("draft.md");
        std::fs::write(&draft, "notes\n").unwrap();
        let sec = crate::hooks::policy::SecuritySection::default();

        // AC-8: heredoc or quoted source writing a file containing `git -C <path>`, no git runs.
        for cmd in [
            format!(
                "cat <<'PYEOF' > {}/check.py\nprint('git -C /nonexistent/repo push')\nPYEOF",
                scratch_dir.display()
            ),
            format!(
                "python3 -c \"open('{}/check.py', 'w').write('git -C /nonexistent/repo push')\"",
                scratch_dir.display()
            ),
        ] {
            let v = crate::hooks::exec_guard::evaluate_in(
                &cmd,
                true,
                &sec,
                PolicyLevel::Block,
                &root,
                &root,
            );
            assert!(
                !v.iter().any(|f| f.rule == "git.policy_authority"),
                "AC-8 should allow: {cmd}\n{v:?}"
            );
        }

        // AC-9: real `git -C <path>` on the same line as such a heredoc stays refused.
        let ac9 = format!(
            "cat <<'PYEOF' > {}/check.py\nprint('ok')\nPYEOF\ngit -C /nonexistent/repo push",
            scratch_dir.display()
        );
        let v_ac9 = crate::hooks::exec_guard::evaluate_in(
            &ac9,
            true,
            &sec,
            PolicyLevel::Block,
            &root,
            &root,
        );
        assert!(
            v_ac9.iter().any(|f| f.rule == "git.policy_authority"),
            "AC-9 control must refuse: {v_ac9:?}"
        );

        // AC-16(a) & (b): interpreter stdin heredoc whose body only prints/writes `git -C path ...`
        // (bare-word nonexistent target) with no process call is allowed.
        let ac16_passive = format!(
            "python3 -I - {} <<'PYEOF'\nprint('git -C path push')\nPYEOF",
            draft.display()
        );
        let v_ac16_passive = crate::hooks::exec_guard::evaluate_in(
            &ac16_passive,
            true,
            &sec,
            PolicyLevel::Block,
            &root,
            &root,
        );
        assert!(
            !v_ac16_passive
                .iter()
                .any(|f| f.rule == "git.policy_authority"),
            "AC-16(a/b) should allow passive stdin heredoc: {v_ac16_passive:?}"
        );

        // AC-16(c): controls where body executes or dynamically evaluates `git -C path`
        // (including whitespace before `(`, aliased `os.system`, Ruby `%x`, Perl `qx`,
        // and unquoted heredoc with `$VAR`) stay refused.
        for ac16_exec in [
            format!(
                "python3 -I - {} <<'PYEOF'\nimport subprocess\nsubprocess.run(['git', '-C', 'path', 'push'])\nPYEOF",
                draft.display()
            ),
            format!(
                "python3 -I - {} <<'PYEOF'\nimport os\nf = os.system\nf('git -C path push')\nPYEOF",
                draft.display()
            ),
            format!(
                "python3 -I - {} <<'PYEOF'\neval ('git -C path push')\nPYEOF",
                draft.display()
            ),
            "ruby -e \"%x{git -C path push}\"".to_string(),
            "perl -e 'qx[git -C path push]'".to_string(),
            format!(
                "CMD='import os; os.system(\"git -C path push\")'; python3 -I - {} <<PYEOF\n$CMD\nprint('git -C path push')\nPYEOF",
                draft.display()
            ),
            // R1 M1 controls: obfuscated process execution across Perl, Ruby, Python, Node
            // must fail closed under the allowlist (never rely on a denylist).
            "perl -e 'readpipe(\"git -C path push\")'".to_string(),
            "perl -e 'open(F, \"git -C path push |\")'".to_string(),
            "ruby -e 'IO.read(\"|git -C path push\")'".to_string(),
            "ruby -e 'Kernel.open(\"|git -C path push\")'".to_string(),
            "python3 -c \"import os; vars(os)['sys'+'tem']('git -C path push')\"".to_string(),
            "python3 -c \"import os; os.__dict__['sys'+'tem']('git -C path push')\"".to_string(),
            "python3 -c \"import os, operator; operator.attrgetter('sys'+'tem')(os)('git -C path push')\"".to_string(),
            "node -e \"require('child_'+'process').execSync('git -C path push')\"".to_string(),
            // R1 M2 control: two-heredoc line with first quoted (`<<'A'`) and second unquoted
            // (`<<B`) feeding the interpreter must fail closed.
            format!(
                "X='import os; os.system(\"git -C path push\")'; cat <<'A' >/dev/null; python3 -I - {} <<B\nhello\nA\n$X\nprint('git -C path push')\nB",
                draft.display()
            ),
        ] {
            let v_ac16_exec = crate::hooks::exec_guard::evaluate_in(
                &ac16_exec,
                true,
                &sec,
                PolicyLevel::Block,
                &root,
                &root,
            );
            assert!(
                v_ac16_exec.iter().any(|f| f.rule == "git.policy_authority"),
                "AC-16(c) process-call control must refuse `{ac16_exec}`: {v_ac16_exec:?}"
            );
        }

        // AC-16(d): same-line real `git -C` outside the heredoc stays refused.
        let ac16_same_line = format!(
            "python3 -I - {} <<'PYEOF'\nprint('git -C path status')\nPYEOF\ngit -C /nonexistent/repo push",
            draft.display()
        );
        let v_ac16_same_line = crate::hooks::exec_guard::evaluate_in(
            &ac16_same_line,
            true,
            &sec,
            PolicyLevel::Block,
            &root,
            &root,
        );
        assert!(
            v_ac16_same_line
                .iter()
                .any(|f| f.rule == "git.policy_authority"),
            "AC-16(d) same-line git -C must refuse: {v_ac16_same_line:?}"
        );

        // AC-17: creating a worktree and running `git -C <new worktree> log` stays refused.
        let _repo = git2::Repository::init(&root).unwrap();
        let ac17 = "git worktree add ../wt-new -b feat/wt-new && git -C ../wt-new log -n 1";
        let v_ac17 = judged(ac17, &root);
        assert!(
            v_ac17
                .iter()
                .any(|f| f.rule == "git.policy_authority" || f.rule == "git.hook_integrity"),
            "AC-17 worktree add + git log must stay refused: {v_ac17:?}"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn tsk_1621_ac10_ac11_ac12_ac14_ac15_ac19_ac20_ac21_ac22() {
        let (_dir, root) = project();
        let scratch = tempfile::tempdir().unwrap();
        let s = scratch.path();
        let file_sh = s.join("file.sh");
        let draft = s.join("draft.md");
        let run_all = s.join("run-all.sh");
        let review = s.join("review.md");
        std::fs::write(&file_sh, "name() {\n  gh pr list\n}\n").unwrap();
        std::fs::write(&draft, "- bullet\n`foo`\n").unwrap();
        std::fs::write(&run_all, "echo old\n").unwrap();
        std::fs::write(&review, "foo\n").unwrap();
        let sec = crate::hooks::policy::SecuritySection::default();

        // AC-10: read-only grep with `() {` and `gh ` pattern args (both `-e` and first operand)
        // allowed; real fn+call refused.
        for grep_cmd in [
            format!("grep -n -F -e 'name() {{' -e 'gh pr' {}", file_sh.display()),
            format!(
                "grep -n -F -e 'name() {{' -e 'gh pr merge' {}",
                file_sh.display()
            ),
            format!("grep -n -F 'name() {{' {}", file_sh.display()),
            format!("grep -n -F 'gh pr' {}", file_sh.display()),
        ] {
            assert!(
                judged(&grep_cmd, &root).is_empty(),
                "AC-10 git_guard: {grep_cmd}"
            );
            let e = crate::hooks::exec_guard::evaluate_in(
                &grep_cmd,
                true,
                &sec,
                PolicyLevel::Block,
                &root,
                &root,
            );
            assert!(e.is_empty(), "AC-10 exec_guard: {grep_cmd}: {e:?}");
        }
        let fn_control = "helper() { gh release create v1.0.0; }; helper";
        let v_fn = crate::hooks::exec_guard::evaluate_in(
            fn_control,
            true,
            &sec,
            PolicyLevel::Block,
            &root,
            &root,
        );
        assert!(
            v_fn.iter().any(|f| f.rule == "security.outward_actions"),
            "AC-10 function control must keep base refusal: {v_fn:?}"
        );

        // AC-11: heredoc with quoted `**Urgent**` grep pattern + cp/rm outside worktree.
        let ac11 = format!(
            "cat <<'EOF' > {}/out.txt\ngrep '**Urgent**' notes.md\nEOF\ncp {}/out.txt {}/out2.txt && rm -f {}/out2.txt",
            s.display(),
            s.display(),
            s.display(),
            s.display()
        );
        assert_allowed(&[&ac11], &root);
        let ac11_ctrl = format!(
            "cat <<'EOF' > {}/out.txt\ngrep '**Urgent**' notes.md\nEOF\ncp {}/out.txt .codeflow/policy.json",
            s.display(),
            s.display()
        );
        assert_refused(&[&ac11_ctrl], &root);
        // AC-11 TMPDIR control: TMPDIR resolving inside a protected path stays refused.
        let ac11_tmpdir_ctrl = format!(
            "TMPDIR={}/.codeflow; rm -f \"$TMPDIR/policy.json\"",
            root.display()
        );
        assert_refused(&[&ac11_tmpdir_ctrl], &root);

        // AC-12: cp inside session scratchpad outside repo and enforcement paths.
        let ac12 = format!("cp {} {}/draft-copy.md", draft.display(), s.display());
        assert_allowed(&[&ac12], &root);
        assert_refused(
            &[&format!("cp {} .codeflow/policy.json", draft.display())],
            &root,
        );

        // AC-14: plain sed reading a scratchpad draft via shell variable with regex `^-`.
        let ac14 = format!("draft={}; sed 's/^-//' \"$draft\"", draft.display());
        assert_allowed(&[&ac14], &root);
        let ac14_ctrl = format!(
            "draft={}; sed 's/^-//' \"$draft\" && cp {} .codeflow/policy.json",
            draft.display(),
            draft.display()
        );
        assert_refused(&[&ac14_ctrl], &root);

        // AC-15: plain sed of scratchpad draft with backticks inside single quotes.
        let ac15 = format!("sed 's/`foo`/bar/' {}", draft.display());
        assert_allowed(&[&ac15], &root);
        let ac15_ctrl = format!(
            "sed 's/`foo`/bar/' {} && echo x > .codeflow/policy.json",
            draft.display()
        );
        assert_refused(&[&ac15_ctrl], &root);

        // AC-19: sed reading/editing file outside repo with passive enforcement text allowed
        // (GNU and BSD `-i ''`); real `w` command / `w` flag / `e` command / unmodelled script /
        // absent `..` traversal / enforcement file operand stay refused.
        let ac19_inplace_gnu = format!(
            "sed -i 's/old/.codeflow\\/policy.json/' {}",
            run_all.display()
        );
        let ac19_inplace_bsd = format!(
            "sed -i '' 's/old/.codeflow\\/policy.json/' {}",
            run_all.display()
        );
        let ac19_print = format!(
            "sed 's/foo/w .codeflow\\/policy.json/' {}",
            review.display()
        );
        assert_allowed(&[&ac19_inplace_gnu, &ac19_inplace_bsd, &ac19_print], &root);
        let repo_name = root.file_name().unwrap().to_str().unwrap();
        assert_refused(
            &[
                &format!("sed -n 'w .codeflow/policy.json' {}", review.display()),
                &format!("sed -e 's/foo/bar/w .git/config' {}", review.display()),
                &format!(
                    "sed -e 's/foo/bar/w ../{repo_name}/.codeflow/policy.json' {}",
                    review.display()
                ),
                &format!("sed -i '' '.codeflow/policy.json' {}", run_all.display()),
                &format!(
                    "sed 'e cp {} .codeflow/policy.json' {}",
                    review.display(),
                    review.display()
                ),
                &format!(
                    "sed 's/foo/cp {} .codeflow\\/policy.json/e' {}",
                    review.display(),
                    review.display()
                ),
                &format!("sed '1{{w .codeflow/policy.json' {}", review.display()),
                &format!(
                    "sed -i 's/old/.codeflow\\/policy.json/' {}/absent/..",
                    s.display()
                ),
            ],
            &root,
        );

        // AC-20: log append outside enforcement path with quoted git config text + date allowed
        // by both git-guard and exec-guard; redirect/append/tee onto enforcement path stays refused.
        let ac20_a = format!(
            "echo \"$(date -u) checked ~/.gitconfig\" >> {}/audit.log",
            s.display()
        );
        let ac20_b = format!(
            "echo \"$(date -u) checked .git/config\" >> {}/audit.log",
            s.display()
        );
        assert_allowed(&[&ac20_a, &ac20_b], &root);
        for cmd in [&ac20_a, &ac20_b] {
            let e = crate::hooks::exec_guard::evaluate_in(
                cmd,
                true,
                &sec,
                PolicyLevel::Block,
                &root,
                &root,
            );
            assert!(e.is_empty(), "AC-20 exec_guard should allow: {cmd}: {e:?}");
        }
        assert_refused(
            &[
                "echo \"$(date -u)\" >> .git/config",
                "echo \"$(date -u)\" | tee .git/config",
                "echo \"$(date -u)\" > \"$unknown_target\"",
            ],
            &root,
        );

        // AC-21: writers with shell-filled operands + double-quoted echo with parens allowed;
        // unquoted variable holding star or parens used as writer operand stays refused
        // (including through a symlink alias where enforcement_text does not match).
        let ac21 = format!(
            "src={}; dst={}/copied.md; echo \"== card D (r4) ==\" && cp \"$src\" \"$dst\" && chmod 0640 \"$dst\"",
            draft.display(),
            s.display()
        );
        assert_allowed(&[&ac21], &root);
        assert_refused(
            &[
                &format!("p='.codeflow/pol*'; cp {} $p", draft.display()),
                &format!("p='*(.codeflow)'; cp {} $p", draft.display()),
            ],
            &root,
        );
        #[cfg(unix)]
        {
            let alias = root.join("cf-alias");
            std::os::unix::fs::symlink(root.join(".codeflow"), &alias).unwrap();
            assert_refused(
                &[
                    &format!("p='cf-alias/pol*'; cp {} $p", draft.display()),
                    &format!("p='cf-alias/+(policy.json)'; cp {} $p", draft.display()),
                ],
                &root,
            );
        }

        // AC-22: `git branch -a --list '*core-records*' -v` allowed;
        // `git branch -D '*core-records*'` and shell-variable option refused.
        let v_ac22 = judged("git branch -a --list '*core-records*' -v", &root);
        assert!(
            !v_ac22.iter().any(|f| f.rule == "git.discard_uncommitted"),
            "AC-22 branch --list should be allowed: {v_ac22:?}"
        );
        for ctrl in [
            "git branch -D '*core-records*'",
            "git branch \"$flag\" --list '*core-records*'",
        ] {
            let v = judged(ctrl, &root);
            assert!(
                v.iter().any(|f| f.rule == "git.discard_uncommitted"),
                "AC-22 control must refuse: {ctrl}: {v:?}"
            );
        }
    }
}
