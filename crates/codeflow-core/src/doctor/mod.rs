//! Infrastructure health checks.
//!
//! The doctor core: a small registry of named checks that run concurrently
//! and report pass/warn/fail with timing. The CLI layer renders results and
//! adds the enforcement-matrix view (charter section 3.1). Checks verify the
//! v2 surface only: the binary's hook subcommands, harness availability,
//! `.codeflow/` config validity and writability, and network reachability.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::error::DoctorError;
use crate::model_qualification;
use crate::remedy::{self, Finding, Remedy};
use crate::scaffold::manifest::{Ownership, RegionFormat};
use crate::scaffold::region;
use crate::scaffold::sha256_hex;
use crate::scaffold::state::InstalledManifest;

mod ci_pin;
mod codex_profile;
mod git_config;
mod grok_hooks;
mod guard_timeouts;
mod instruction_overrides;
mod remote_perimeter;
mod sandbox;
mod startup_files;

pub use codex_profile::{
    builder_launch_root, probe_codex_builder_grants, probe_codex_builder_profile,
    CodexBuilderProbe, CodexLoad, GrantCheck, GrantProbe, ProjectLayer, CODEX_BUILDER_OVERRIDES,
};

/// Outcome of a health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Fail,
    /// A warning, with the step that clears it (SPC-013 R-80).
    Warn(Remedy),
    /// A state doctor cannot read, with the manual step that confirms it
    /// (TSK-147 AC-1), or an advisory guideline above its number with the
    /// step that clears it (TSK-267). Never fails and never warns.
    Note(Remedy),
}

impl Status {
    /// Whether this is a warning.
    #[must_use]
    pub fn is_warn(&self) -> bool {
        matches!(self, Self::Warn(_))
    }
}

/// Result of a single doctor check.
#[derive(Debug, Clone, Serialize)]
pub struct CheckResult {
    pub name: String,
    pub status: Status,
    pub message: String,
    #[serde(serialize_with = "duration_millis::serialize")]
    pub duration: Duration,
}

/// Serialization helper for Duration as milliseconds.
mod duration_millis {
    use serde::Serializer;
    use std::time::Duration;

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        let ms = u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        s.serialize_u64(ms)
    }
}

/// The user's home directory (`HOME`, else `USERPROFILE`), or the current
/// directory when neither is set.
fn user_home() -> PathBuf {
    crate::portable_path::user_home().unwrap_or_else(|| PathBuf::from("."))
}

/// Callback to locate an executable by name.
type LookPathFn = fn(&str) -> Result<String, String>;

/// Callback to read an environment variable.
type EnvVarFn = fn(&str) -> Option<std::ffi::OsString>;

/// Callback to execute a command with arguments.
type ExecCommandFn = fn(&str, &[&str]) -> Result<String, String>;

/// Callback to execute a command with UTF-8 stdin.
type ExecCommandStdinFn = fn(&str, &[&str], &str) -> Result<String, String>;

/// Callback that judges a hook payload in this process with the exec-guard
/// handler `codeflow hook exec-guard --contract 3` runs, under the
/// catastrophic-command floor alone and with nothing else read or recorded.
type GuardCanaryFn = fn(&str) -> CapturedRun;

/// Callback that says what `codeflow update` would do with a file (relative
/// to the project root), by update's own steps; `None` when update does not
/// manage it.
type UpdatePlanFn =
    fn(
        &Path,
        &str,
    ) -> Result<Option<crate::scaffold::update::Decision>, crate::scaffold::ScaffoldError>;

/// Callback that says which project overrides `codeflow update` would apply
/// to the project at a root, checked as update checks them (TSK-1302).
type OverridePlanFn =
    fn(&Path) -> Result<crate::scaffold::overrides::Plan, crate::scaffold::ScaffoldError>;

/// How a run ended: its exit code (`None` when a signal ended it) and what
/// it printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapturedRun {
    /// The exit code, or `None` when a signal ended the process.
    pub code: Option<i32>,
    /// Everything the process printed on stdout.
    pub stdout: String,
    /// Everything the process printed on stderr.
    pub stderr: String,
}

/// Configuration for doctor checks.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Project root directory.
    pub project_dir: String,
    /// Locates executables. Returns Ok(path) or Err.
    pub look_path: Option<LookPathFn>,
    /// Runs a command and returns its output.
    pub exec_command: Option<ExecCommandFn>,
    /// Runs a command with text on stdin and returns its output.
    pub exec_command_stdin: Option<ExecCommandStdinFn>,
    /// The exec-guard handler, judged in this process under the
    /// catastrophic-command floor with fixed inputs: the grok guard canary.
    /// The CLI supplies the handler `codeflow hook exec-guard` runs, with no
    /// policy, repository, working directory or environment read and no
    /// refusal recorded. `None` runs no canary. Doctor never executes a
    /// binary to prove a refusal, since a path can be swapped between
    /// finding the binary and running it.
    pub guard_canary: Option<GuardCanaryFn>,
    /// What `codeflow update` would do with a hook file, by update's own
    /// steps (the shipped manifest, the installed record and baseline,
    /// `[scaffold] ignore`, symlinks); the CLI supplies it from its
    /// embedded assets. `None` says no file is repaired, so each gets the
    /// hand edit.
    pub update_plan: Option<UpdatePlanFn>,
    /// The project overrides `codeflow update` would apply, by update's own
    /// check against the shipped kernel, floor list and skills; the CLI
    /// supplies it from its embedded assets. `None` checks no overrides.
    pub override_plan: Option<OverridePlanFn>,
    /// The path the running doctor was started from, only to report
    /// whether PATH resolves `codeflow` elsewhere; never executed.
    pub codeflow_exe: Option<PathBuf>,
    /// User-owned `CodeFlow` home holding the personal catalog overlay and the
    /// recorded canary observations. `None` reads neither; the CLI supplies
    /// `CODEFLOW_HOME`. Never derived from `qualification_dir`.
    pub codeflow_home: Option<PathBuf>,
    /// User-owned qualified-binding directory. `None` loads no binding
    /// records; the CLI supplies `CODEFLOW_HOME/qualified-bindings`.
    pub qualification_dir: Option<PathBuf>,
    /// The home directory whose `.codex/` and `.grok/` hold the harnesses'
    /// trust records. `None` is the user's home (Codex honours
    /// `CODEX_HOME`); tests pass a directory of their own.
    pub harness_home: Option<PathBuf>,
    /// Reads the harnesses' environment variables (`CODEX_HOME`,
    /// `GROK_HOME`, `GROK_FOLDER_TRUST`); `None` reads the process
    /// environment.
    pub env_var: Option<EnvVarFn>,
    /// The branch-protection profile `remote-perimeter` compares the owned
    /// rulesets with (`solo-administrator` or `independent-review`);
    /// `None` compares none, and the security floor is judged either way.
    pub remote_profile: Option<String>,
}

impl Options {
    fn env(&self, name: &str) -> Option<std::ffi::OsString> {
        self.env_var
            .map_or_else(|| std::env::var_os(name), |read| read(name))
    }

    /// Where Codex keeps its state: `CODEX_HOME`, else `~/.codex`.
    fn codex_home(&self) -> PathBuf {
        match &self.harness_home {
            Some(home) => home.join(".codex"),
            None => self
                .env("CODEX_HOME")
                .filter(|home| !home.is_empty())
                .map_or_else(|| user_home().join(".codex"), PathBuf::from),
        }
    }

    /// Where Grok keeps its state: `GROK_HOME` when set and not empty, else
    /// `~/.grok` (xai-dirs `resolve_grok_home`).
    fn grok_home(&self) -> PathBuf {
        match &self.harness_home {
            Some(home) => home.join(".grok"),
            None => self
                .env("GROK_HOME")
                .filter(|home| !home.is_empty())
                .map_or_else(|| user_home().join(".grok"), PathBuf::from),
        }
    }

    fn do_look_path(&self, name: &str) -> Result<String, String> {
        if let Some(f) = self.look_path {
            f(name)
        } else {
            which::which(name).map_err(|e| e.to_string()).and_then(|p| {
                p.to_str()
                    .map(str::to_string)
                    .ok_or_else(|| "the program's path is not valid UTF-8".to_string())
            })
        }
    }

    fn do_exec(&self, cmd: &str, args: &[&str]) -> Result<String, String> {
        if let Some(f) = self.exec_command {
            f(cmd, args)
        } else {
            let output = crate::git::process(cmd)
                .args(args)
                .output()
                .map_err(|e| e.to_string())?;
            if output.status.success() {
                Ok(String::from_utf8_lossy(&output.stdout).to_string())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).to_string())
            }
        }
    }

    fn do_exec_bounded(
        &self,
        cmd: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<String, String> {
        if let Some(f) = self.exec_command {
            f(cmd, args)
        } else {
            run_bounded_command(cmd, args, timeout)
        }
    }

    /// [`Self::do_exec_bounded`] for an answer doctor judges: the whole of
    /// it, or an error, never a shortened answer (TSK-1347).
    fn do_read_bounded(
        &self,
        cmd: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<String, String> {
        if let Some(f) = self.exec_command {
            f(cmd, args)
        } else {
            run_complete_command(cmd, args, timeout, HOST_ANSWER_BYTES)
        }
    }

    fn do_exec_stdin(&self, cmd: &str, args: &[&str], stdin: &str) -> Result<String, String> {
        if let Some(f) = self.exec_command_stdin {
            f(cmd, args, stdin)
        } else {
            // Stdin is written while stdout and stderr are drained, so the
            // command's output cannot deadlock against a large input.
            let output = crate::git::output_with_input(
                crate::git::process(cmd).args(args),
                stdin.as_bytes(),
            )
            .map_err(|error| error.to_string())?;
            if output.status.success() {
                Ok(String::from_utf8_lossy(&output.stdout).to_string())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).to_string())
            }
        }
    }
}

/// Hook subcommands that must be functional (charter section 3.3): the
/// three Claude-layer hooks plus the five git-hook shims.
const HOOK_SUBCOMMANDS: &[(&str, &str)] = &[
    ("hook", "git-guard"),
    ("hook", "session-orient"),
    ("hook", "session-summary"),
    ("git-hook", "pre-commit"),
    ("git-hook", "commit-msg"),
    ("git-hook", "pre-merge-commit"),
    ("git-hook", "reference-transaction"),
    ("git-hook", "pre-push"),
];

/// Shipped-asset path (`src` in the scaffold manifest) of the CI workflow;
/// used to locate the installed workflow's dest in the installed-file record,
/// so a relocated workflow is still found.
const CI_ASSET_SRC: &str = "ci/codeflow-ci.yml";

/// Canonical dest for the CI workflow when the installed manifest is silent.
const CI_DEFAULT_DEST: &str = ".github/workflows/codeflow-ci.yml";

/// Sentinels of the placeholder install steps older scaffolds shipped: the
/// GitHub workflow's loud `::error::`, and the copy-in platform files'
/// comment. Current templates install the target-pinned release instead.
const CI_PLACEHOLDER_MARKS: [&str; 2] = [
    "install step is an unwired PLACEHOLDER",
    "PLACEHOLDER: install the codeflow binary",
];
const MAX_SETTINGS_BYTES: u64 = 16 * 1024 * 1024;
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const VERSION_PROBE_OUTPUT_BYTES: usize = 64 * 1024;
/// The most of a host's answer doctor reads. A workflow file is often longer
/// than a version probe keeps: the shipped `codeflow-ci.yml` is.
const HOST_ANSWER_BYTES: usize = 16 * 1024 * 1024;
const VERSION_PROBE_POLL: Duration = Duration::from_millis(10);

/// Ordered list of all check names.
const CHECK_NAMES: &[&str] = &[
    "hooks",
    "claude",
    "codex",
    "grok",
    "guard-timeouts",
    "startup-files",
    "sandbox",
    "git-config-includes",
    "config",
    "permissions",
    "policy-source",
    "secret-engine",
    "network",
    "delegates",
    "model-bindings",
    "delegate-roundtrip",
    "repo-integrity",
    "ci-perimeter",
    "remote-perimeter",
    "managed-drift",
    "overrides",
    "customization",
    "instructions",
    "reading",
    "test-config",
    "id-registry",
    "adopter-fit",
];

/// Return the ordered list of all available check names.
#[must_use]
pub fn check_names() -> Vec<&'static str> {
    CHECK_NAMES.to_vec()
}

/// Type alias for individual check functions.
type CheckFn = fn(&Options) -> CheckResult;

/// Build the check registry mapping names to functions.
fn check_registry() -> HashMap<&'static str, CheckFn> {
    let mut m: HashMap<&'static str, CheckFn> = HashMap::new();
    m.insert("hooks", check_hooks);
    m.insert("policy-source", check_policy_source);
    m.insert("secret-engine", check_secret_engine);
    m.insert("claude", check_claude);
    m.insert("codex", check_codex);
    m.insert("grok", check_grok);
    m.insert("guard-timeouts", guard_timeouts::check);
    m.insert("startup-files", startup_files::check);
    m.insert("sandbox", sandbox::check);
    m.insert("git-config-includes", git_config::check);
    m.insert("config", check_config);
    m.insert("permissions", check_permissions);
    m.insert("network", check_network);
    m.insert("delegates", check_delegates);
    m.insert("model-bindings", check_model_bindings);
    m.insert("delegate-roundtrip", check_delegate_roundtrip);
    m.insert("repo-integrity", check_repo_integrity);
    m.insert("ci-perimeter", check_ci_perimeter);
    m.insert("remote-perimeter", remote_perimeter::check);
    m.insert("managed-drift", check_managed_drift);
    m.insert("overrides", instruction_overrides::check);
    m.insert("customization", check_customization);
    m.insert("instructions", check_instructions);
    m.insert("reading", check_reading);
    m.insert("test-config", check_test_config);
    m.insert("id-registry", check_id_registry);
    m.insert("adopter-fit", check_adopter_fit);
    m
}

/// Run all checks concurrently and return results in canonical order.
///
/// Uses `tokio::task::spawn_blocking` for concurrent execution. Individual
/// check failures are captured in the returned `CheckResult` items.
pub async fn run_all(opts: &Options) -> Vec<CheckResult> {
    let registry = check_registry();
    let mut handles = Vec::with_capacity(CHECK_NAMES.len());

    for &name in CHECK_NAMES {
        let f = registry[name];
        let opts_clone = opts.clone();
        handles.push(tokio::task::spawn_blocking(move || f(&opts_clone)));
    }

    let mut results = Vec::with_capacity(CHECK_NAMES.len());
    for handle in handles {
        match handle.await {
            Ok(result) => results.push(result),
            Err(e) => results.push(CheckResult {
                name: "unknown".to_string(),
                status: Status::Fail,
                message: format!("task join error: {e}"),
                duration: Duration::ZERO,
            }),
        }
    }
    results
}

/// Run a single named check.
///
/// # Errors
///
/// Returns `DoctorError::CheckNotFound` if the name is not in the registry.
pub fn run_check(name: &str, opts: &Options) -> Result<CheckResult, DoctorError> {
    let registry = check_registry();
    let f = registry
        .get(name)
        .ok_or_else(|| DoctorError::CheckNotFound(name.to_string()))?;
    Ok(f(opts))
}

// ---------------------------------------------------------------------------
// Individual check functions
// ---------------------------------------------------------------------------

fn check_hooks(opts: &Options) -> CheckResult {
    let start = Instant::now();

    let Ok(codeflow_bin) = opts.do_look_path("codeflow") else {
        return CheckResult {
            name: "hooks".into(),
            status: Status::Fail,
            message: format!(
                "codeflow binary not found in PATH; {}; then codeflow update",
                crate::hooks::landed_policy::INSTALL
            ),
            duration: start.elapsed(),
        };
    };

    if opts
        .do_exec(&codeflow_bin, &["git-hook", "capabilities"])
        .map_or(true, |s| s.strip_suffix('\n').unwrap_or(&s) != "hooks 3")
    {
        return CheckResult {
            name: "hooks".into(),
            status: Status::Fail,
            message: format!(
                "codeflow binary is older than hook contract 3; {}; then codeflow update",
                crate::hooks::landed_policy::INSTALL
            ),
            duration: start.elapsed(),
        };
    }
    let mut failing = Vec::new();
    for &(group, subcommand) in HOOK_SUBCOMMANDS {
        if opts
            .do_exec(&codeflow_bin, &[group, subcommand, "--help"])
            .is_err()
        {
            failing.push(format!("{group} {subcommand}"));
        }
    }

    if !failing.is_empty() {
        return CheckResult {
            name: "hooks".into(),
            status: Status::Fail,
            message: format!(
                "{} hook subcommand(s) not responding: {}",
                failing.len(),
                failing.join(", ")
            ),
            duration: start.elapsed(),
        };
    }

    // Responding subcommands prove the binary answers — not that git will
    // call it. A fresh clone keeps the committed shims but loses the local
    // `core.hooksPath` wiring, leaving zero local git gates behind a green
    // doctor. Resolve the ACTIVE hooks dir the same way orient's gates line
    // does and warn when the shims are not what git runs.
    let root = Path::new(&opts.project_dir);
    match hooks_wiring(root) {
        Wiring::Read => {
            if let Some(warning) = git_dir_hooks_finding(root) {
                return CheckResult {
                    name: "hooks".into(),
                    status: Status::Warn(warning.remedy),
                    message: warning.text,
                    duration: start.elapsed(),
                };
            }
        }
        Wiring::Unreadable(message) => {
            return CheckResult {
                name: "hooks".into(),
                status: Status::Fail,
                message,
                duration: start.elapsed(),
            };
        }
        Wiring::Broken(warning) => {
            return CheckResult {
                name: "hooks".into(),
                status: Status::Warn(warning.remedy),
                message: warning.text,
                duration: start.elapsed(),
            };
        }
        Wiring::Unverified(note) => {
            return CheckResult {
                name: "hooks".into(),
                status: Status::Note(note.remedy),
                message: note.text,
                duration: start.elapsed(),
            };
        }
    }

    CheckResult {
        name: "hooks".into(),
        status: Status::Pass,
        message: format!("all {} hook subcommands functional", HOOK_SUBCOMMANDS.len()),
        duration: start.elapsed(),
    }
}

/// Hooks in the repository's own hooks folder that git stopped running when
/// `core.hooksPath` was set to the codeflow shims (`pre-commit install`
/// output, or hooks written by hand). Init reported them as a choice; this
/// keeps the choice visible until the adopter makes it.
fn git_dir_hooks_finding(root: &Path) -> Option<Finding> {
    use crate::scaffold::detect::{self, CODEFLOW_HOOKS_PATH};
    // This optional note only names hooks displaced by a known setting.
    // The authoritative wiring check below reports configuration read errors.
    if !crate::scaffold::hooks_path::form(root).ok()?.is_codeflow() {
        return None;
    }
    let found = detect::git_dir_hooks(root)?;
    Some(Finding::new(
        format!(
            "git does not run the hooks in {} while core.hooksPath names CodeFlow's {CODEFLOW_HOOKS_PATH}: {}",
            found.dir,
            found.names.join(", ")
        ),
        remedy::DOCTOR_GIT_DIR_HOOKS.with(&[("path", &found.dir)]),
    ))
}

/// The finding for a hooks path `CodeFlow` wrote: none for the managed form
/// (wired), a warning naming `codeflow update` for the earlier relative
/// form and a stale path (ADR-0099). `None` for an unset or foreign path,
/// which the wiring check reads further.
fn codeflow_form_wiring(form: &crate::scaffold::hooks_path::HooksPathForm) -> Option<Wiring> {
    use crate::scaffold::detect::CODEFLOW_HOOKS_PATH;
    use crate::scaffold::hooks_path::HooksPathForm;
    match form {
        HooksPathForm::Managed => Some(Wiring::Read),
        HooksPathForm::Relative => Some(Wiring::Broken(Finding::new(
            format!(
                "core.hooksPath is the relative `{CODEFLOW_HOOKS_PATH}`, which git reads from the directory each command runs in; CodeFlow writes the absolute path of the managed hooks"
            ),
            remedy::DOCTOR_HOOKS_PATH.remedy(),
        ))),
        HooksPathForm::Stale(value) => {
            let value = crate::git::display_key(value);
            Some(Wiring::Broken(Finding::new(
                format!(
                    "core.hooksPath ({value}) does not reach the managed hooks of a working tree of this repository (moved or renamed repository, or removed worktree?)"
                ),
                remedy::DOCTOR_HOOKS_PATH.remedy(),
            )))
        }
        HooksPathForm::Unset | HooksPathForm::Foreign(_) => None,
    }
}

/// `path` for a message: relative to `root` when it lies under it, else in
/// full. Either side may be spelled through a symbolic link (a macOS
/// temporary folder is), so the canonical spellings are compared too.
fn shown_under_root(root: &Path, path: &Path) -> String {
    let roots = [Some(root.to_path_buf()), root.canonicalize().ok()];
    let paths = [Some(path.to_path_buf()), path.canonicalize().ok()];
    let relative = paths.iter().flatten().find_map(|path| {
        roots
            .iter()
            .flatten()
            .find_map(|root| path.strip_prefix(root).ok().map(Path::to_path_buf))
    });
    crate::git::display_path(relative.as_deref().unwrap_or(path))
}

/// Another manager's relative `core.hooksPath`: git reads it from the
/// directory each command runs in, so this is a note about the classes of
/// invocation it misses (TSK-1395). The manager's own install step may
/// write it back, so it never warns. `None` for any other form.
fn manager_relative_hooks_path(
    form: &crate::scaffold::hooks_path::HooksPathForm,
    active: &Path,
    path: &str,
) -> Option<Finding> {
    let crate::scaffold::hooks_path::HooksPathForm::Foreign(value) = form else {
        return None;
    };
    if Path::new(value).is_absolute() {
        return None;
    }
    let shown = crate::git::display_key(value);
    let absolute = crate::git::display_path(active);
    Some(Finding::new(
        format!(
            "core.hooksPath ({shown}) is relative, so git reads it from the directory each command runs in: commands run inside the git directory, or that name the repository by flag or environment from another directory, do not reach the hooks in {path}; reading those hooks also cannot show that they run the codeflow shims"
        ),
        remedy::DOCTOR_MANAGER_HOOKS_PATH_RELATIVE.with(&[("absolute", &absolute)]),
    ))
}

/// The shims folder as a manager's hook should call it: the absolute path
/// `CodeFlow` writes for `core.hooksPath` (ADR-0099), so the call does not
/// depend on the directory a hook runs in. Falls back to `shims` itself.
fn shims_absolute(root: &Path, shims: &Path) -> String {
    crate::scaffold::hooks_path::target(root).map_or_else(
        |_| crate::git::display_path(shims),
        |target| crate::git::display_path(Path::new(&target)),
    )
}

/// What reading the hook files shows about git calling the codeflow shims.
enum Wiring {
    /// Nothing to verify (no shims, not a git repository), or git's active
    /// hooks dir is the shims dir itself.
    Read,
    /// A hook git runs cannot call its shim: missing, not executable, or no
    /// shim named outside a comment. Reading proves this negative.
    Broken(Finding),
    /// Hook inventory or content could not be obtained.
    Unreadable(String),
    /// Another manager's hooks are executable and name every shim. Reading
    /// cannot prove they run it (TSK-147 round 4 F6), so this is a note
    /// that names the git event which confirms it.
    Unverified(Finding),
}

/// Whether git's active hooks dir (resolved like `orient`: `core.hooksPath`,
/// else the common dir's `hooks/`) runs the codeflow shims the repo ships.
/// It flags, it never guesses: a recorded `git_hooks = "unwired"` (another
/// hook manager owned the hooks at init, deliberately not clobbered) gets
/// its own remedy text.
fn hooks_wiring(root: &Path) -> Wiring {
    use crate::scaffold::detect::CODEFLOW_HOOKS_PATH;
    use crate::scaffold::state::{ProjectState, GIT_HOOKS_UNWIRED};

    let shims = root.join(CODEFLOW_HOOKS_PATH);
    match crate::absence::proven_absent(&shims.join("pre-commit")) {
        Ok(true) => return Wiring::Read,
        Ok(false) => {
            if let Err(error) = std::fs::metadata(shims.join("pre-commit")) {
                return Wiring::Unreadable(format!(
                    "cannot inspect hook shim: {error}; repair .codeflow/git-hooks/pre-commit"
                ));
            }
        }
        Err(error) => {
            return Wiring::Unreadable(format!(
                "cannot inspect hook shim: {error}; repair .codeflow/git-hooks/pre-commit"
            ))
        }
    }
    // CodeFlow writes one absolute path to a working tree's managed hooks
    // (ADR-0099). Its earlier relative form, and a path that no working tree
    // of this repository holds (a moved repository, a removed worktree), are
    // reported for `codeflow update` to rewrite.
    let form = match crate::scaffold::hooks_path::form(root) {
        Ok(form) => form,
        Err(error) => {
            return Wiring::Unreadable(format!("cannot read Git hook configuration: {error}"))
        }
    };
    if let Some(wiring) = codeflow_form_wiring(&form) {
        return wiring;
    }
    let active = match crate::hooks::orient::git_hooks_dir(root) {
        Ok(Some(active)) => active,
        Ok(None) => return Wiring::Read,
        Err(error) => {
            return Wiring::Unreadable(format!("cannot read Git hook directory: {error}"))
        }
    };
    let wired = match (active.canonicalize(), shims.canonicalize()) {
        (Ok(a), Ok(s)) => a == s,
        _ => active == shims,
    };
    if wired {
        return Wiring::Read;
    }
    // A path is a field in the message (TSK-388).
    let path = shown_under_root(root, &active);
    let uncalled = match shims_not_called(&active, &shims) {
        Ok(names) => names,
        Err(error) => return Wiring::Unreadable(format!("cannot read hook wiring: {error}")),
    };
    if uncalled.is_empty() {
        if let Some(note) = manager_relative_hooks_path(&form, &active, &path) {
            return Wiring::Unverified(note);
        }
        return Wiring::Unverified(Finding::new(
            format!(
                "the hooks git runs in {path} are executable and name every codeflow shim (wiring not verified: reading a hook cannot show that it runs the shim)"
            ),
            remedy::DOCTOR_HOOK_WIRING_UNSEEN.with(&[("path", &path)]),
        ));
    }

    let recorded_unwired = ProjectState::exists(root)
        && ProjectState::load(root).is_ok_and(|s| s.git_hooks == GIT_HOOKS_UNWIRED);
    Wiring::Broken(if recorded_unwired {
        Finding::new(
            format!(
                "codeflow shims are not git's active hooks (recorded git_hooks = \"unwired\": another hook manager owns {path}), and its hooks do not call: {}",
                uncalled.join(", ")
            ),
            remedy::DOCTOR_HOOK_MANAGER.with(&[
                ("path", &path),
                ("hooks", &uncalled.join(", ")),
                ("shims", &shims_absolute(root, &shims)),
            ]),
        )
    } else {
        Finding::new(
            format!(
                "hook subcommands respond, but the codeflow shims are not git's active hooks (fresh clone?), and the hooks git runs do not call: {}",
                uncalled.join(", ")
            ),
            remedy::DOCTOR_HOOKS_PATH.remedy(),
        )
    })
}

/// The shims in `shims` that git's active hooks in `active` do not call,
/// each with why. A hook calls its shim when git runs it, which needs the
/// file to be executable (githooks(5): a hook that is not executable is
/// ignored), and a live line of it, not a comment, names
/// `.codeflow/git-hooks/<name>`. An empty result proves nothing more: a
/// named shim may still never run, which only a git event shows.
fn shims_not_called(active: &Path, shims: &Path) -> Result<Vec<String>, String> {
    use crate::scaffold::detect::CODEFLOW_HOOKS_PATH;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(shims).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_file()
        {
            names.push(
                entry
                    .file_name()
                    .into_string()
                    .map_err(|_| "shim name is not valid UTF-8")?,
            );
        }
    }
    names.sort();
    let mut uncalled = Vec::new();
    for name in names {
        let hook = active.join(&name);
        let text = match crate::bounded_file::read_regular_to_string(&hook) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                uncalled.push(format!("{name} (no hook)"));
                continue;
            }
            Err(error) => return Err(format!("{}: {error}", crate::git::display_path(&hook))),
        };
        let call = format!("{CODEFLOW_HOOKS_PATH}/{name}");
        let why = if !crate::scaffold::detect::is_executable(&hook) {
            "not executable"
        } else if text
            .split('\n')
            .any(|line| shell_code(line).contains(&call))
        {
            continue;
        } else {
            "no live call"
        };
        uncalled.push(format!("{name} ({why})"));
    }
    Ok(uncalled)
}

/// A shell line without its comment: from a `#` that starts a word.
fn shell_code(line: &str) -> &str {
    let mut previous = ' ';
    for (at, c) in line.char_indices() {
        if c == '#' && matches!(previous, ' ' | '\t' | '\n') {
            return &line[..at];
        }
        previous = c;
    }
    line
}

fn check_claude(opts: &Options) -> CheckResult {
    let start = Instant::now();

    match opts.do_look_path("claude") {
        Ok(_) => CheckResult {
            name: "claude".into(),
            status: Status::Pass,
            message: "claude CLI found".into(),
            duration: start.elapsed(),
        },
        // Warn, not fail: git hooks + CI are the canonical enforcement
        // plane (charter section 9); codeflow works without a harness.
        Err(_) => CheckResult {
            name: "claude".into(),
            status: Status::Warn(
                remedy::DOCTOR_TOOL_MISSING
                    .with(&[("tool", "the claude CLI"), ("check", "claude")]),
            ),
            message: "claude CLI not found in PATH (Claude-layer hooks inactive)".into(),
            duration: start.elapsed(),
        },
    }
}

fn input_absent(path: &Path) -> std::io::Result<bool> {
    if crate::absence::proven_absent(path)? {
        return Ok(true);
    }
    std::fs::metadata(path)?;
    Ok(false)
}

fn input_failure(
    name: &str,
    start: Instant,
    path: &Path,
    error: impl std::fmt::Display,
) -> CheckResult {
    CheckResult {
        name: name.into(),
        status: Status::Fail,
        // The path and the error (which can name the path again) are
        // fields: a line break in either stays in this line (TSK-388).
        message: format!(
            "cannot read {}: {}; repair the file or its parent directories, then rerun `codeflow doctor --check {name}`",
            crate::git::display_path(path),
            crate::git::display_line(&error.to_string())
        ),
        duration: start.elapsed(),
    }
}

/// Codex harness wiring (ADR-0008). `.codex/hooks.json` binds the same
/// `codeflow hook` guards to an interactive codex session that
/// `.claude/settings.json` binds to Claude Code, but only after a one-time
/// trust step (`/hooks` inside codex). Doctor reads Codex's recorded trust
/// statically, and a static reading proves only that a hook does NOT run:
/// an untrusted, changed or disabled hook is a Warn with the one-time step.
/// A configuration that matches is a Note, "configured; runtime not
/// verified", naming the real hook event that verifies it; doctor never
/// passes it without an observed run (TSK-147 round 3). A linked worktree,
/// whose hooks Codex takes from the main checkout, is a note that doctor
/// cannot verify it. Warn, not fail: git hooks + CI bind a codex session
/// regardless (charter section 9); the in-session layer is fast feedback,
/// not the boundary.
fn check_codex(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let hooks_json = Path::new(&opts.project_dir)
        .join(".codex")
        .join("hooks.json");

    let absent = match input_absent(&hooks_json) {
        Ok(absent) => absent,
        Err(error) => return input_failure("codex", start, &hooks_json, error),
    };
    if absent {
        return CheckResult {
            name: "codex".into(),
            status: Status::Pass,
            message: "no .codex/hooks.json (codex in-session hook plane not scaffolded)".into(),
            duration: start.elapsed(),
        };
    }

    let presence = if opts.do_look_path("codex").is_ok() {
        "codex CLI found"
    } else {
        "codex CLI not found in PATH"
    };
    let approve =
        "run `/hooks` inside interactive codex once and approve and enable the CodeFlow hooks";
    let observe = "start codex in this project and confirm a real hook event ran, such as the CodeFlow session-orient context at session start";
    let root = Path::new(&opts.project_dir);
    let repo = match crate::hooks::RepoInfo::discover(root) {
        Ok(repo) => repo,
        Err(error) => {
            return CheckResult {
                name: "codex".into(),
                status: Status::Fail,
                message: format!("cannot read repository context: {error}"),
                duration: start.elapsed(),
            }
        }
    };
    let trust = if repo.is_some_and(|info| info.is_worktree) {
        Err("a linked worktree, whose project hooks codex takes from the main checkout".to_string())
    } else {
        codex_hook_trust(&hooks_json, &opts.codex_home())
    };
    let (status, message) = match trust {
        Ok((trusted, total)) if trusted == total => (
            Status::Note(remedy::DOCTOR_UNSEEN.with(&[("step", observe)])),
            format!(
                ".codex/hooks.json present, {presence}: codex has {trusted} of {total} hooks trusted and enabled (configured; runtime not verified)"
            ),
        ),
        Ok((trusted, total)) => (
            Status::Warn(remedy::DOCTOR_HARNESS_APPROVAL.with(&[("step", approve), ("check", "codex")])),
            format!(
                ".codex/hooks.json present, {presence}: codex runs {trusted} of {total} hooks; an untrusted, changed or disabled hook does not run (git hooks and CI enforce regardless)"
            ),
        ),
        Err(why) => (
            Status::Note(remedy::DOCTOR_UNSEEN.with(&[("step", approve)])),
            format!(".codex/hooks.json present, {presence}: codex trust not read ({why})"),
        ),
    };
    CheckResult {
        name: "codex".into(),
        status,
        message,
        duration: start.elapsed(),
    }
}

/// The hook events Codex reads from a hooks file (`HookEventsToml`, Codex
/// 0.157.1); it ignores any other key.
const CODEX_EVENTS: [&str; 12] = [
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "PreCompact",
    "PostCompact",
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "SubagentStart",
    "SubagentStop",
    "Stop",
    "Interrupt",
];

/// A Codex hooks file, read with Codex's own types (`HooksFile`,
/// `MatcherGroup`, `HookHandlerConfig` in `codex-rs/config`, 0.157.1), so a
/// file Codex refuses is never counted as a set of hooks.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct CodexHooksFile {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    hooks: serde_json::Map<String, serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct CodexMatcherGroup {
    #[serde(default)]
    matcher: Option<String>,
    #[serde(default)]
    hooks: Vec<CodexHandler>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "type")]
#[allow(dead_code)]
enum CodexHandler {
    #[serde(rename = "command")]
    Command {
        command: String,
        #[serde(default, rename = "commandWindows", alias = "command_windows")]
        command_windows: Option<String>,
        #[serde(default, rename = "timeout")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "async")]
        asynchronous: bool,
        #[serde(default, rename = "statusMessage")]
        status_message: Option<String>,
        #[serde(default, rename = "additionalContextLimit")]
        additional_context_limit: Option<usize>,
    },
    #[serde(rename = "mcp_tool")]
    McpTool {
        server: String,
        tool: String,
        #[serde(default)]
        input: serde_json::Map<String, serde_json::Value>,
        #[serde(default, rename = "timeout")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "statusMessage")]
        status_message: Option<String>,
    },
    #[serde(rename = "prompt")]
    Prompt {},
    #[serde(rename = "agent")]
    Agent {},
}

/// One `hooks.state` record as Codex reads it (`HookStateToml`): a record
/// whose fields have other types is skipped whole (`config_rules.rs`).
#[derive(serde::Deserialize, Default)]
struct CodexHookState {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    trusted_hash: Option<String>,
}

/// How many of the project's Codex hooks run as they are now, of how many.
/// Codex runs a project hook only when the user's `config.toml` (the only
/// layer allowed to write hook state) holds a readable
/// `hooks.state."<hooks.json>:<event>:<group>:<handler>"` record that does
/// not disable it and whose `trusted_hash` is `sha256:` and the SHA-256 of
/// the sorted-key JSON of `{event_name, matcher, hooks: [handler]}`, the
/// handler normalized to `type`, `command`, `timeout` and `async` (checked
/// against the hashes Codex 0.157.1 recorded; an absent matcher is left
/// out, as the TOML value Codex builds the identity through cannot hold
/// it). `Err` when the hooks file does not read as Codex reads it, wires no
/// hook, or holds a hook shape that hash does not cover.
fn codex_hook_trust(hooks_json: &Path, codex_home: &Path) -> Result<(usize, usize), String> {
    let text = crate::bounded_file::read_regular_to_string(hooks_json)
        .map_err(|e| format!("hooks.json: {e}"))?;
    let file: CodexHooksFile =
        serde_json::from_str(&text).map_err(|e| format!("hooks.json as codex reads it: {e}"))?;
    let config = match crate::bounded_file::read_regular_to_string(&codex_home.join("config.toml"))
    {
        Ok(text) => text
            .parse::<toml::Table>()
            .map_err(|e| format!("codex config.toml: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(e) => return Err(format!("codex config.toml: {e}")),
    };
    let states = codex_hook_states(&config);
    // The keys name the file as Codex resolved it; on Windows that may be
    // the plain or the verbatim (`\\?\C:\`) canonical form.
    let canonical = hooks_json.canonicalize().ok();
    let paths: BTreeSet<String> = std::iter::once(hooks_json.to_path_buf())
        .chain(canonical.clone())
        .chain(canonical.map(crate::portable_path::without_verbatim))
        .map(|path| path.display().to_string())
        .collect();
    let (mut running, mut total) = (0, 0);
    for event in CODEX_EVENTS {
        let Some(groups) = file.hooks.get(event) else {
            continue;
        };
        let groups: Vec<CodexMatcherGroup> = serde_json::from_value(groups.clone())
            .map_err(|e| format!("hooks.json {event} as codex reads it: {e}"))?;
        let event_name = snake_case(event);
        for (g, group) in groups.iter().enumerate() {
            for (h, handler) in group.hooks.iter().enumerate() {
                total += 1;
                let hash = codex_hook_hash(event, group.matcher.as_deref(), handler)
                    .map_err(|why| format!("{event} hook {g}:{h} {why}"))?;
                let runs = paths.iter().any(|path| {
                    states
                        .get(&format!("{path}:{event_name}:{g}:{h}"))
                        .is_some_and(|state| {
                            state.enabled != Some(false)
                                && state.trusted_hash.as_deref() == Some(hash.as_str())
                        })
                });
                running += usize::from(runs);
            }
        }
    }
    if total == 0 {
        return Err("hooks.json wires no hook codex reads".into());
    }
    Ok((running, total))
}

/// The trust hash Codex records for one handler of an `event` group, over
/// the identity Codex hashes once it has normalized the hook (discovery.rs
/// `append_matcher_groups`, `normalize_command_hook` and `hook_hash`,
/// 36650394): no matcher on `UserPromptSubmit`, `Stop` and `Interrupt`
/// (common.rs `matcher_pattern_for_event`), and the timeout at its default,
/// floor or cap. `Err` for what Codex skips, a matcher that does not
/// compile or an empty command, and for a handler shape doctor cannot hash.
fn codex_hook_hash(
    event: &str,
    matcher: Option<&str>,
    handler: &CodexHandler,
) -> Result<String, String> {
    let matcher = match event {
        "UserPromptSubmit" | "Stop" | "Interrupt" => None,
        _ => matcher,
    };
    if let Some(pattern) = matcher {
        let plain = pattern.is_empty()
            || pattern == "*"
            || pattern
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '|');
        if !plain && regex::Regex::new(pattern).is_err() {
            return Err(format!(
                "has a matcher {pattern:?} codex rejects, so codex skips its group"
            ));
        }
    }
    let CodexHandler::Command {
        command,
        command_windows: None,
        timeout_sec,
        asynchronous,
        status_message: None,
        additional_context_limit: None,
    } = handler
    else {
        return Err("has a shape doctor cannot hash".into());
    };
    if command.trim().is_empty() {
        return Err("has an empty command, which codex skips".into());
    }
    let timeout = match event {
        "SessionEnd" | "Interrupt" => timeout_sec.unwrap_or(1).clamp(1, 3),
        _ => timeout_sec.unwrap_or(600).max(1),
    };
    let handler = format!(
        "{{\"async\":{asynchronous},\"command\":{},\"timeout\":{timeout},\"type\":\"command\"}}",
        serde_json::Value::from(command.as_str())
    );
    // Codex builds the identity through a TOML value, which cannot hold an
    // absent matcher: the key is left out (discovery.rs).
    let matcher = matcher.map_or_else(String::new, |matcher| {
        format!(",\"matcher\":{}", serde_json::Value::from(matcher))
    });
    let identity = format!(
        "{{\"event_name\":{},\"hooks\":[{handler}]{matcher}}}",
        serde_json::Value::from(snake_case(event).as_str()),
    );
    Ok(format!("sha256:{}", sha256_hex(identity.as_bytes())))
}

/// The user's hook state records as Codex merges them: each record read
/// whole and skipped when it does not read, keys trimmed, fields merged in
/// order.
fn codex_hook_states(config: &toml::Table) -> BTreeMap<String, CodexHookState> {
    let mut states: BTreeMap<String, CodexHookState> = BTreeMap::new();
    let Some(table) = config
        .get("hooks")
        .and_then(|hooks| hooks.get("state"))
        .and_then(toml::Value::as_table)
    else {
        return states;
    };
    for (key, value) in table {
        let Ok(state) = value.clone().try_into::<CodexHookState>() else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let merged = states.entry(key.to_string()).or_default();
        if state.enabled.is_some() {
            merged.enabled = state.enabled;
        }
        if state.trusted_hash.is_some() {
            merged.trusted_hash = state.trusted_hash;
        }
    }
    states
}

/// `PreToolUse` as Codex keys it: `pre_tool_use`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Grok Build in-session wiring. Project hooks live in `.grok/hooks/*.json`
/// (Grok also scans `.claude/settings.json` when compat is on) and load
/// only in a trusted folder: `/hooks-trust` (or `--trust`) records it in
/// `~/.grok/trusted_folders.toml`, which this check reads. An untrusted
/// folder is a Warn; a trusted or ungated one is a Note, "configured;
/// runtime not verified", since a static reading never proves a hook runs
/// (TSK-147 round 3). Warn, not fail: git hooks + CI bind a Grok session
/// regardless. TSK-215: a `CodeFlow` hook command with a `$` warns, since
/// grok skips it as an unset template; otherwise a shipped exec-guard
/// bound where the shell tool hits it judges a canary in this process, and
/// one that does not refuse warns. Doctor executes nothing for it: a
/// customised guard is reported unverified.
fn check_grok(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = Path::new(&opts.project_dir);
    let hooks_dir = root.join(".grok").join("hooks");
    let has_project_hooks = (|| -> std::io::Result<bool> {
        if input_absent(&hooks_dir)? {
            return Ok(false);
        }
        let mut found = false;
        for entry in std::fs::read_dir(&hooks_dir)? {
            let entry = entry?;
            if entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                // An existing hook entry must be obtainable even when another entry matched.
                std::fs::metadata(entry.path())?;
                found = true;
            }
        }
        Ok(found)
    })();
    let has_project_hooks = match has_project_hooks {
        Ok(found) => found,
        Err(error) => return input_failure("grok", start, &hooks_dir, error),
    };

    if !has_project_hooks {
        return CheckResult {
            name: "grok".into(),
            status: Status::Pass,
            message: "no .grok/hooks/*.json (grok in-session hook plane not scaffolded)".into(),
            duration: start.elapsed(),
        };
    }

    let presence = if opts.do_look_path("grok").is_ok() {
        "grok CLI found"
    } else {
        "grok CLI not found in PATH"
    };
    let trust =
        "run `/hooks-trust` in grok inside this project once (or start grok with `--trust`)";
    let observe = "start grok in this project and confirm a real hook event ran, such as the CodeFlow guard answering a shell command";
    let env = opts.env("GROK_FOLDER_TRUST");
    if env.as_ref().is_some_and(|value| value.to_str().is_none()) {
        return CheckResult {
            name: "grok".into(),
            status: Status::Fail,
            message: "cannot read GROK_FOLDER_TRUST as text".into(),
            duration: start.elapsed(),
        };
    }
    let (status, message) = match grok_folder_trust(root, &opts.grok_home(), env.as_deref().and_then(std::ffi::OsStr::to_str)) {
        GrokTrust::Trusted => (
            Status::Note(remedy::DOCTOR_UNSEEN.with(&[("step", observe)])),
            format!(".grok/hooks present, {presence}: grok trusts this folder, so project hooks should load (configured; runtime not verified)"),
        ),
        GrokTrust::Ungated => (
            Status::Note(remedy::DOCTOR_UNSEEN.with(&[("step", observe)])),
            format!(".grok/hooks present, {presence}: grok folder trust is turned off, so project hooks should load ungated (configured; runtime not verified)"),
        ),
        GrokTrust::Untrusted => (
            Status::Warn(remedy::DOCTOR_HARNESS_APPROVAL.with(&[("step", trust), ("check", "grok")])),
            format!(
                ".grok/hooks present, {presence}: grok does not trust this folder, so its project hooks are skipped (git hooks and CI enforce regardless)"
            ),
        ),
        GrokTrust::Unverifiable(why) => (
            Status::Note(remedy::DOCTOR_UNSEEN.with(&[("step", trust)])),
            format!(".grok/hooks present, {presence}: grok trust not read ({why})"),
        ),
        GrokTrust::Unreadable(why) => {
            let step = format!(
                "repair or remove {}, then {trust}",
                crate::git::display_path(&opts.grok_home().join("trusted_folders.toml"))
            );
            (
                Status::Warn(remedy::DOCTOR_HARNESS_APPROVAL.with(&[("step", &step), ("check", "grok")])),
                format!(
                    ".grok/hooks present, {presence}: grok cannot read its trust store, so it trusts no folder and skips project hooks ({why})"
                ),
            )
        }
    };
    // Trust decides whether grok loads the hooks; these decide whether a
    // loaded hook can run and refuse. A hook problem outranks trust: it
    // stays after the folder is trusted.
    let templated = match grok_hooks::templated(root) {
        Ok(templated) => templated,
        Err(error) => {
            return CheckResult {
                name: "grok".into(),
                status: Status::Fail,
                message: error,
                duration: start.elapsed(),
            }
        }
    };
    let (status, message) = if templated.is_empty() {
        let note = grok_path_note(opts, root);
        match grok_canary(opts, root) {
            GrokCanary::Refused => (
                status,
                format!("{message}; canary: the shipped shell guard grok runs refused a dangerous command (exit 2 with a deny answer, judged in process by this doctor's exec-guard handler under the catastrophic-command floor, reading no policy, repository or environment; nothing was executed){note}"),
            ),
            GrokCanary::NotRun(why) => (status, format!("{message}; guard canary not run ({why}){note}")),
            GrokCanary::Customised(files) => (
                status,
                format!("{message}; the CodeFlow shell guard in {files} differs from the shipped handler (its command, timeout or env), and doctor never runs hook text or environment from the repository, so it is unverified{note}"),
            ),
            GrokCanary::NoGuard => {
                let (remedy, why) = missing_guard_repair(opts, root);
                (
                    Status::Warn(remedy),
                    format!(".grok/hooks present, {presence}: no CodeFlow exec-guard is bound to PreToolUse in the hook files grok reads, so grok runs shell commands unguarded{why} (git hooks and CI enforce regardless)"),
                )
            }
            GrokCanary::NotRefused(why) => (
                Status::Warn(remedy::DOCTOR_GROK_HOOKS.with(&[("path", ".grok/hooks/codeflow.json")])),
                format!(".grok/hooks present, {presence}: the shell guard grok runs did not refuse a canary dangerous command ({why}), so it does not protect a grok session (git hooks and CI enforce regardless){note}"),
            ),
        }
    } else {
        let files = templated.join(", ");
        // `codeflow update` repairs a file only where its own steps rewrite
        // it or propose a merge beside it; any other file is the adopter's
        // to fix by hand, and the finding says why update leaves it.
        let mut managed: Vec<&str> = Vec::new();
        let mut unmanaged: Vec<&str> = Vec::new();
        let mut left = String::new();
        for path in &templated {
            use crate::scaffold::update::Decision;
            let decision = opts.update_plan.and_then(|plan| match plan(root, path) {
                Ok(decision) => decision,
                Err(error) => Some(crate::scaffold::update::Decision::Unproven(
                    crate::scaffold::Shown::from(&error),
                )),
            });
            let repairs = match &decision {
                Some(Decision::Rewrite(text)) => !grok_hooks::keeps_templates(text),
                Some(Decision::ConflictProposal(_)) => true,
                _ => false,
            };
            if repairs {
                managed.push(path);
            } else {
                left.push_str(&update_leaves(
                    root,
                    path,
                    decision.as_ref(),
                    "a CodeFlow hook command with a `$` stays",
                ));
                unmanaged.push(path);
            }
        }
        let pending: Vec<String> = managed
            .iter()
            .map(|path| format!("{path}.new"))
            .filter(|new| root.join(new).is_file())
            .collect();
        let pending = if pending.is_empty() {
            String::new()
        } else {
            format!(
                "; `codeflow update` left the edited file as it was and wrote {}, which waits to be resolved",
                pending.join(", ")
            )
        };
        // Each file gets its own step: update for those it repairs, the
        // hand edit for the rest, both when both kinds are present.
        let by_update = remedy::DOCTOR_GROK_HOOKS.with(&[("path", &managed.join(", "))]);
        let by_hand = remedy::DOCTOR_GROK_UNMANAGED_HOOKS.with(&[("path", &unmanaged.join(", "))]);
        let remedy = match (managed.is_empty(), unmanaged.is_empty()) {
            (false, false) => by_update.and(&by_hand),
            (false, true) => by_update,
            (true, _) => by_hand,
        };
        (
            Status::Warn(remedy),
            format!(".grok/hooks present, {presence}: grok skips the CodeFlow hook commands in {files}, since each carries a `$` grok reads as an unset environment variable, so those CodeFlow hooks do not run in a grok session{pending}{left} (git hooks and CI enforce regardless)"),
        )
    };
    CheckResult {
        name: "grok".into(),
        status,
        message,
        duration: start.elapsed(),
    }
}

/// Why `codeflow update` leaves a hook file grok reads unrepaired, as a
/// `; ...` clause, by its own decision for the file; `consequence` says
/// what stays wrong where update merges the project's edit.
fn update_leaves(
    root: &Path,
    path: &str,
    decision: Option<&crate::scaffold::update::Decision>,
    consequence: &str,
) -> String {
    use crate::scaffold::update::Decision;
    match decision {
        Some(Decision::Unproven(error)) => {
            format!("; cannot read update inputs for {path}: {error}; no repair is proven")
        }
        Some(Decision::KeptUserModification) => {
            let baseline = format!(".codeflow/.baseline/{path}");
            let shipped = if root.join(&baseline).is_file() {
                format!(", and {baseline} holds that shipped version")
            } else {
                String::new()
            };
            format!("; `codeflow update` leaves your edit to {path} as it is and writes no `.new`, since the shipped version has not changed since it was last installed{shipped}")
        }
        Some(Decision::Skipped(reason)) => format!("; `codeflow update` skips {path}: {reason}"),
        Some(Decision::Rewrite(_)) => {
            format!("; `codeflow update` merges {path} and keeps your edit, so {consequence}")
        }
        Some(Decision::ConflictProposal(_)) => format!(
            "; the merge `codeflow update` proposes for {path} keeps your edit, so {consequence}"
        ),
        None if root.join(path).exists() => {
            format!("; `codeflow update` does not manage {path}")
        }
        Some(Decision::Current) | None => String::new(),
    }
}

/// The step that binds the shell guard again, with why update leaves each
/// file: `codeflow update` where its own steps would bind a shipped guard
/// in a file it manages (a rewrite, or a `.new` proposal holding it), else
/// the hand edit that adds the shipped guard group, which the clause
/// quotes.
fn missing_guard_repair(opts: &Options, root: &Path) -> (remedy::Remedy, String) {
    use crate::scaffold::update::Decision;
    let mut why = String::new();
    for path in grok_hooks::GUARD_FILES {
        let decision = opts.update_plan.and_then(|plan| match plan(root, path) {
            Ok(decision) => decision,
            Err(error) => Some(crate::scaffold::update::Decision::Unproven(
                crate::scaffold::Shown::from(&error),
            )),
        });
        let restores = match &decision {
            Some(Decision::Rewrite(text)) => grok_hooks::binds_shipped_guard(text),
            Some(Decision::ConflictProposal(text)) => grok_hooks::proposes_shipped_guard(text),
            _ => false,
        };
        if restores {
            return (
                remedy::DOCTOR_GROK_HOOKS.with(&[("path", path)]),
                String::new(),
            );
        }
        why.push_str(&update_leaves(
            root,
            path,
            decision.as_ref(),
            "the shell guard stays out of it",
        ));
    }
    let path = grok_hooks::GUARD_FILES[0];
    let group = grok_hooks::shipped_guard_group();
    (
        remedy::DOCTOR_GROK_MISSING_GUARD.with(&[("path", path)]),
        format!("{why}; the shipped guard group is `{group}`"),
    )
}

/// The outcome of checking the shell guard grok would run.
enum GrokCanary {
    /// The shipped guard refused the canary with the blocking contract.
    Refused,
    /// The shipped guard did not refuse; why, in one line.
    NotRefused(String),
    /// No `CodeFlow` exec-guard is bound where grok's shell tool hits it.
    NoGuard,
    /// Only customised exec-guard commands are bound, in these files;
    /// doctor never runs repository hook text, so they stay unverified.
    Customised(String),
    /// Doctor could not run the canary here; why.
    NotRun(String),
}

/// Check the exec-guard grok runs before a shell tool call without running
/// anything the repository controls. When a shipped exec-guard handler is
/// bound where the shell tool hits it, doctor judges a fixed canary payload
/// with the handler `codeflow hook exec-guard --contract 3` runs, in this
/// process and under the catastrophic-command floor alone, which no policy
/// relaxes. No policy file, repository, working directory or environment is
/// read and no refusal is recorded, so the judgement is a function of the
/// fixed payload and runs to completion with no thread or timeout. No
/// binary is executed, so no file swapped in on disk can answer for it. It
/// counts as refused only on grok's blocking contract: exit 2, a reason on
/// stderr and a JSON deny answer on stdout. It does not start grok.
fn grok_canary(opts: &Options, root: &Path) -> GrokCanary {
    match grok_hooks::shell_guard(root) {
        grok_hooks::ShellGuard::Unproven(error) => return GrokCanary::NotRun(error),
        grok_hooks::ShellGuard::Missing => return GrokCanary::NoGuard,
        grok_hooks::ShellGuard::Customised(files) => {
            return GrokCanary::Customised(files.join(", "))
        }
        grok_hooks::ShellGuard::Shipped => {}
    }
    let Some(canary) = opts.guard_canary else {
        return GrokCanary::NotRun("this doctor carries no exec-guard to judge it with".into());
    };
    let run = canary(grok_hooks::CANARY_PAYLOAD);
    let reason = run
        .stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty());
    let deny = grok_hooks::is_deny_answer(&run.stdout);
    match (run.code, reason, deny) {
        (Some(2), Some(_), true) => GrokCanary::Refused,
        (Some(0), _, false) => GrokCanary::NotRefused("it allowed the command".into()),
        (Some(2), Some(_), false) => {
            GrokCanary::NotRefused("it exited 2 without the JSON deny answer grok reads".into())
        }
        (code, reason, _) => {
            let ended = code.map_or_else(
                || "a signal ended it".to_string(),
                |code| format!("exit {code}"),
            );
            GrokCanary::NotRefused(match reason {
                Some(reason) => format!("{ended}: {reason}"),
                None => format!("{ended} with no reason on stderr"),
            })
        }
    }
}

/// Where the PATH doctor runs with resolves `codeflow`, as information
/// doctor does not verify and never runs: grok runs the shipped hooks'
/// `codeflow` through its own PATH, which may differ.
fn grok_path_note(opts: &Options, root: &Path) -> String {
    let path = opts.env("PATH").unwrap_or_default();
    let Some(found) = grok_hooks::path_codeflow(std::ffi::OsStr::new(&path), root) else {
        return "; PATH resolves no codeflow, so a grok started with this PATH would block every shell command as a missing binary (unverified)".into();
    };
    let inside = if std::fs::canonicalize(root).is_ok_and(|root| found.starts_with(root)) {
        ", inside this repository".to_string()
    } else {
        String::new()
    };
    let other = opts
        .codeflow_exe
        .as_ref()
        .and_then(|exe| std::fs::canonicalize(exe).ok())
        .filter(|own| *own != found)
        .map(|own| {
            format!(
                ", not this doctor binary {}",
                crate::git::display_path(&own)
            )
        })
        .unwrap_or_default();
    let flags = format!("{inside}{other}");
    format!(
        "; PATH resolves codeflow to {}{flags} (unverified; doctor does not run it)",
        crate::git::display_path(&found)
    )
}

/// Grok's decision for a project folder.
enum GrokTrust {
    Trusted,
    Untrusted,
    /// Grok cannot read its trust store, so it trusts no folder.
    Unreadable(String),
    /// Folder trust is turned off by `GROK_FOLDER_TRUST`, the user config or
    /// the managed config.
    Ungated,
    /// Grok decides from state doctor cannot reproduce.
    Unverifiable(String),
}

/// A Grok trust store as Grok reads it (`TrustDocument` and `FolderTrust`
/// in `xai-grok-workspace/src/trust.rs`): a store that does not read whole
/// is unreadable, and an unreadable store trusts nothing.
#[derive(serde::Deserialize, Default)]
struct GrokTrustDocument {
    #[serde(default)]
    folders: BTreeMap<String, GrokFolderTrust>,
}

#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct GrokFolderTrust {
    trusted: bool,
    #[serde(default)]
    decided_at: Option<i64>,
}

/// A boolean as Grok reads one from the environment (`xai-grok-env`).
fn grok_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "enabled" => Some(true),
        "0" | "false" | "no" | "off" | "disabled" => Some(false),
        _ => None,
    }
}

/// Whether Grok gates project hooks on folder trust, in Grok's order:
/// `GROK_FOLDER_TRUST`, then `[folder_trust] enabled` in the user config,
/// then in the managed config, else on (`feature_enabled` in
/// `folder_trust.rs`). A config Grok cannot parse is skipped, as Grok skips
/// it. `Err` for a layer with `[[version_overrides]]`, which Grok applies
/// for its own version before it reads the setting (loader.rs
/// `load_config_file`). Doctor cannot see Grok's remote setting, which can
/// only turn the gate off, or whether the binary is a local build, which
/// never gates.
fn grok_gate_enabled(env: Option<&str>, grok_home: &Path) -> Result<bool, String> {
    if let Some(value) = env.and_then(grok_bool) {
        return Ok(value);
    }
    for name in ["config.toml", "managed_config.toml"] {
        let path = grok_home.join(name);
        if !path
            .try_exists()
            .map_err(|error| format!("cannot inspect {name}: {error}"))?
        {
            continue;
        }
        let text = crate::bounded_file::read_regular_to_string(&path)
            .map_err(|error| format!("cannot read {name}: {error}"))?;
        let table = text
            .parse::<toml::Table>()
            .map_err(|error| format!("cannot parse {name}: {error}"))?;
        if table.contains_key("version_overrides") {
            return Err(format!(
                "{name} has version_overrides, which grok applies for its own version"
            ));
        }
        if let Some(enabled) = table
            .get("folder_trust")
            .and_then(|trust| trust.get("enabled"))
            .and_then(toml::Value::as_bool)
        {
            return Ok(enabled);
        }
    }
    Ok(true)
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    crate::portable_path::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A key Grok never lets decide: relative, a filesystem root or the home
/// directory (`is_unsafe_trust_root`).
fn grok_unsafe_root(path: &Path, home: Option<&Path>) -> bool {
    !path.is_absolute()
        || path.parent().is_none()
        || home == Some(canonical_or_owned(path).as_path())
}

/// The key Grok trusts a folder by (`workspace_key` in trust.rs, f0e3be11):
/// a linked worktree's main checkout, else its git working tree, else the
/// folder, and the folder itself where that key would be a root Grok never
/// trusts. A worktree under Grok's own `worktrees/` is keyed by its
/// registry, which the caller reports as unverifiable first.
fn grok_workspace_key(path: &Path, home: Option<&Path>) -> PathBuf {
    let derived = git2::Repository::discover(path)
        .ok()
        .and_then(|repo| {
            if repo.is_worktree() {
                let main = git2::Repository::open(repo.commondir()).ok();
                if let Some(main_dir) = main.as_ref().and_then(git2::Repository::workdir) {
                    if canonical_or_owned(&main_dir.join(".git"))
                        == canonical_or_owned(repo.commondir())
                    {
                        return Some(canonical_or_owned(main_dir));
                    }
                }
            }
            repo.workdir().map(canonical_or_owned)
        })
        .unwrap_or_else(|| canonical_or_owned(path));
    if grok_unsafe_root(&derived, home) {
        canonical_or_owned(path)
    } else {
        derived
    }
}

/// Read Grok's folder trust for `root` as Grok decides it: its workspace
/// key, the recorded keys as written, the longest key that covers it within
/// the same workspace decides, and a tie trusts only when every tied record
/// does (`TrustStore::is_trusted`). Keys that are relative, a filesystem
/// root or the home directory never count. What doctor cannot reproduce is
/// `Unverifiable`: a relative `GROK_HOME`, which Grok refuses for its store
/// and reads its config against its own working directory
/// (`default_path_in`), config patches, and Grok's managed worktrees.
fn grok_folder_trust(root: &Path, grok_home: &Path, env: Option<&str>) -> GrokTrust {
    if !grok_home.is_absolute() {
        return GrokTrust::Unverifiable(
            "GROK_HOME is relative, which grok resolves against its own working directory".into(),
        );
    }
    match grok_gate_enabled(env, grok_home) {
        Ok(false) => return GrokTrust::Ungated,
        Err(why) => return GrokTrust::Unverifiable(why),
        Ok(true) => {}
    }
    let path = grok_home.join("trusted_folders.toml");
    // Read as Grok reads it: the launch-path canary test in codex_hooks
    // holds a fifo here to pause doctor after start-up, so a fifo is opened.
    let document = match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<GrokTrustDocument>(&text) {
            Ok(document) => document,
            Err(e) => return GrokTrust::Unreadable(format!("trusted_folders.toml: {e}")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => GrokTrustDocument::default(),
        Err(e) => return GrokTrust::Unreadable(format!("trusted_folders.toml: {e}")),
    };
    let folder = canonical_or_owned(root);
    if folder.starts_with(canonical_or_owned(&grok_home.join("worktrees"))) {
        return GrokTrust::Unverifiable(
            "a grok worktree, whose trust key grok reads from its worktrees.db".into(),
        );
    }
    let home = crate::portable_path::canonicalize(&user_home()).ok();
    let home = home.as_deref();
    let workspace = |path: &Path| {
        grok_workspace_key(path.ancestors().find(|p| p.exists()).unwrap_or(path), home)
    };
    let query = canonical_or_owned(&grok_workspace_key(&folder, home));
    let query_id = workspace(&query);
    let mut best: Option<usize> = None;
    let mut trusted = false;
    for (key, record) in &document.folders {
        let key = Path::new(key);
        if grok_unsafe_root(key, home) || !query.starts_with(key) || workspace(key) != query_id {
            continue;
        }
        let depth = key.components().count();
        match best {
            Some(d) if depth < d => {}
            Some(d) if depth == d => trusted &= record.trusted,
            _ => {
                best = Some(depth);
                trusted = record.trusted;
            }
        }
    }
    if trusted {
        GrokTrust::Trusted
    } else {
        GrokTrust::Untrusted
    }
}

fn check_config(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let config_dir = Path::new(&opts.project_dir).join(".codeflow");

    let absent = match input_absent(&config_dir) {
        Ok(absent) => absent,
        Err(error) => return input_failure("config", start, &config_dir, error),
    };
    if absent {
        return CheckResult {
            name: "config".into(),
            status: Status::Warn(remedy::DOCTOR_INIT.remedy()),
            message: ".codeflow/ directory not found".into(),
            duration: start.elapsed(),
        };
    }

    let mut invalid_files = Vec::new();
    if let Err(e) = walk_json_files(&config_dir, &mut invalid_files) {
        return CheckResult {
            name: "config".into(),
            status: Status::Fail,
            message: format!("error scanning .codeflow/: {e}"),
            duration: start.elapsed(),
        };
    }

    if !invalid_files.is_empty() {
        return CheckResult {
            name: "config".into(),
            status: Status::Fail,
            message: format!("invalid JSON config files: {}", invalid_files.join(", ")),
            duration: start.elapsed(),
        };
    }

    // The Outcome section's adoption marker (TSK-435): without it every
    // record missing the section only warns, so say how to write it.
    let root = Path::new(&opts.project_dir);
    // A project with no state file has nothing for `update` to mark.
    let stateless = crate::absence::proven_absent(&root.join(crate::scaffold::state::PROJECT_TOML))
        .unwrap_or(false);
    if !stateless
        && crate::workgraph::outcome::Adoption::of(root)
            == crate::workgraph::outcome::Adoption::Unmarked
    {
        return CheckResult {
            name: "config".into(),
            status: Status::Warn(remedy::DOCTOR_OUTCOME_MARKER.remedy()),
            message: "all .codeflow/ JSON files are valid; .codeflow/project.toml has no `outcome_present_uids` marker, so a task or epic without an `## Outcome` section only warns".into(),
            duration: start.elapsed(),
        };
    }

    CheckResult {
        name: "config".into(),
        status: Status::Pass,
        message: "all .codeflow/ JSON files are valid".into(),
        duration: start.elapsed(),
    }
}

/// Validate the schema 5 catalog, the personal overlay, promoted binding
/// records and the project selection, then report illustrative resolutions
/// and the live drift signals that are observable without launching a model.
///
/// The check never claims to observe a selected model or reasoning effort.
/// Those values remain native-interactive evaluation evidence.
fn check_model_bindings(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = if opts.project_dir.is_empty() {
        Path::new(".")
    } else {
        Path::new(&opts.project_dir)
    };
    let inputs = match crate::model_catalog::load_catalog(root).and_then(|catalog| {
        crate::model_catalog::CatalogInputs::load(
            catalog,
            root,
            opts.codeflow_home.as_deref(),
            opts.qualification_dir.as_deref(),
        )
    }) {
        Ok(inputs) => inputs,
        Err(error) => return model_binding_result(start, Status::Fail, error),
    };
    let (report, warned) = match inputs.diagnostic_report() {
        Ok(report) => report,
        Err(error) => return model_binding_result(start, Status::Fail, error),
    };
    let catalog = match model_qualification::harness_catalog() {
        Ok(catalog) => catalog,
        Err(error) => {
            return model_binding_result(
                start,
                Status::Fail,
                format!("embedded harness catalog invalid: {error}"),
            )
        }
    };
    let (status, bindings) = binding_record_drift(opts, &inputs, &catalog);
    let status = match (status, warned) {
        // Catalog warnings (a designated version with no full-suite record,
        // a canary identity drift) clear by qualifying with /cf-evaluate-model.
        (Status::Pass | Status::Note(_), true) => Status::Warn(remedy::DOCTOR_REQUALIFY.remedy()),
        (status, _) => status,
    };
    model_binding_result(start, status, format!("{report}\n{bindings}"))
}

/// Harness-version and settings drift for the loaded binding records. An
/// actively selected record that drifted fails; any other drift warns.
fn binding_record_drift(
    opts: &Options,
    inputs: &crate::model_catalog::CatalogInputs,
    catalog: &BTreeMap<String, model_qualification::HarnessMetadata>,
) -> (Status, String) {
    let records = &inputs.catalog.bindings;
    if records.is_empty() {
        return (
            Status::Pass,
            "no promoted model bindings and no project selection; the managed catalog remains effective"
                .into(),
        );
    }
    let selected: Vec<&crate::model_catalog::BindingReference> = inputs
        .catalog
        .selection
        .iter()
        .flat_map(|selection| &selection.bindings)
        .collect();
    let (drift, unobservable) = observe_binding_drift(opts, records, catalog);
    let active_drift: Vec<&str> = drift
        .iter()
        .filter(|(id, _)| selected.iter().any(|entry| &entry.binding_id == id))
        .map(|(_, message)| message.as_str())
        .collect();
    if !active_drift.is_empty() {
        return (
            Status::Fail,
            format!(
                "active project model selection requires requalification: {}. No override is applied",
                active_drift.join("; ")
            ),
        );
    }
    if !drift.is_empty() {
        return (
            Status::Warn(remedy::DOCTOR_REQUALIFY.remedy()),
            format!(
                "binding requalification required: {}. Requested model/effort remain native-session observations, never inferred by doctor",
                drift
                    .iter()
                    .map(|(_, message)| message.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        );
    }
    if !unobservable.is_empty() {
        return (
            Status::Note(remedy::DOCTOR_CANARY.remedy()),
            format!(
                "{} approved binding(s) are structurally valid; {}",
                records.len(),
                unobservable.join("; ")
            ),
        );
    }
    let selection = if selected.is_empty() {
        "no project selection is active".to_owned()
    } else {
        format!(
            "project selection: {}",
            selected
                .iter()
                .map(|entry| format!("{}={}", entry.role, entry.binding_id))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    (
        Status::Pass,
        format!(
            "{} approved binding(s) passed structural, harness-version, and declared-settings drift checks; {selection}; live model/effort still require native observation",
            records.len()
        ),
    )
}

fn model_binding_result(start: Instant, status: Status, message: impl Into<String>) -> CheckResult {
    CheckResult {
        name: "model-bindings".into(),
        status,
        message: message.into(),
        duration: start.elapsed(),
    }
}

fn observe_binding_drift(
    opts: &Options,
    records: &[model_qualification::QualifiedBinding],
    catalog: &BTreeMap<String, model_qualification::HarnessMetadata>,
) -> (Vec<(String, String)>, Vec<String>) {
    let mut drift = Vec::new();
    let mut unobservable = Vec::new();
    for record in records {
        let harness = &catalog[&record.requested.harness];
        if let Some(probe_id) = &harness.version_probe {
            let probe = model_qualification::trusted_version_probe(probe_id)
                .expect("validated embedded harness probe");
            match opts.do_look_path(probe.command) {
                Ok(command) => {
                    match opts.do_exec_bounded(&command, probe.args, VERSION_PROBE_TIMEOUT) {
                        Ok(observed)
                            if probe_version(
                                probe_id,
                                observed.strip_suffix('\n').unwrap_or(&observed),
                            ) == Some(record.requested.harness_version.as_str()) => {}
                        Ok(observed) => drift.push((
                            record.binding_id.clone(),
                            format!(
                                "{} harness version changed (qualified {:?}, observed {:?})",
                                record.binding_id,
                                record.requested.harness_version,
                                observed.trim()
                            ),
                        )),
                        Err(error) => drift.push((
                            record.binding_id.clone(),
                            format!(
                                "{} harness version probe failed: {error}",
                                record.binding_id
                            ),
                        )),
                    }
                }
                Err(_) => drift.push((
                    record.binding_id.clone(),
                    format!(
                        "{} harness command {} is unavailable",
                        record.binding_id, probe.command
                    ),
                )),
            }
        } else {
            unobservable.push(format!(
                "{} {} version has no external probe",
                record.binding_id, record.requested.harness
            ));
        }
        for source in &record.settings_sources {
            match read_bounded(&source.path, MAX_SETTINGS_BYTES) {
                Ok(bytes) => {
                    let observed = format!("sha256:{}", sha256_hex(&bytes));
                    if observed != source.digest {
                        drift.push((
                            record.binding_id.clone(),
                            format!(
                                "{} settings changed at {}",
                                record.binding_id,
                                crate::git::display_path(&source.path)
                            ),
                        ));
                    }
                }
                Err(error) => drift.push((
                    record.binding_id.clone(),
                    format!(
                        "{} settings source {} cannot be checked: {error}",
                        record.binding_id,
                        crate::git::display_path(&source.path)
                    ),
                )),
            }
        }
    }
    (drift, unobservable)
}

fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    // Opening a fifo blocks, so a non-regular file is refused first.
    if !std::fs::metadata(path)
        .map_err(|error| format!("open: {error}"))?
        .is_file()
    {
        return Err("open: not a regular file".to_string());
    }
    let file = std::fs::File::open(path).map_err(|error| format!("open: {error}"))?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read: {error}"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(format!("exceeds {max_bytes} byte limit"));
    }
    Ok(bytes)
}

fn probe_version<'a>(probe_id: &str, observed: &'a str) -> Option<&'a str> {
    let mut tokens = observed.split_ascii_whitespace();
    match probe_id {
        "claude-cli-version" => tokens.next(),
        "codex-cli-version" if tokens.next() == Some("codex-cli") => tokens.next(),
        "grok-cli-version" if tokens.next() == Some("grok") => tokens.next(),
        _ => None,
    }
}

struct ProbeCapture {
    /// The last bytes read, up to the capture's limit.
    bytes: Vec<u8>,
    /// How many earlier bytes were dropped to keep that bound.
    dropped: usize,
    /// A read error that ended the capture early.
    error: Option<String>,
}

/// What a capture lost: bytes dropped from the front of either stream, and a
/// read error that ended either one early.
#[derive(Debug, Default)]
struct CaptureLoss {
    stdout_dropped: usize,
    stderr_dropped: usize,
    error: Option<String>,
    stdout_utf8: bool,
}

/// Run `cmd` bounded by `timeout`: its stdout when it succeeds, else its
/// stderr. Only the last [`VERSION_PROBE_OUTPUT_BYTES`] of stdout are kept, so
/// this is for a probe that reads a version; an answer doctor judges goes
/// through [`run_complete_command`].
fn run_bounded_command(cmd: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let run = run_captured(cmd, args, timeout, None, None)?;
    if run.code == Some(0) {
        Ok(run.stdout)
    } else {
        Err(run.stderr)
    }
}

/// Run `cmd` bounded by `timeout`: all of its stdout, up to `limit` bytes,
/// when it succeeds, else its stderr. Output over `limit` is an error, so a
/// long answer is never judged from its tail (TSK-1347).
fn run_complete_command(
    cmd: &str,
    args: &[&str],
    timeout: Duration,
    limit: usize,
) -> Result<String, String> {
    let run = run_captured_up_to(cmd, args, timeout, None, None, limit)?;
    if run.code == Some(0) {
        Ok(run.stdout)
    } else {
        Err(run.stderr)
    }
}

/// [`run_captured_with`], keeping only the last
/// [`VERSION_PROBE_OUTPUT_BYTES`] of each stream, as a version or canary
/// probe needs.
fn run_captured(
    cmd: &str,
    args: &[&str],
    timeout: Duration,
    stdin: Option<&str>,
    cwd: Option<&Path>,
) -> Result<CapturedRun, String> {
    run_captured_with(cmd, args, timeout, stdin, cwd, VERSION_PROBE_OUTPUT_BYTES)
        .map(|(run, _)| run)
}

/// [`run_captured_up_to`] with the bound of a version or canary probe
/// (TSK-1003).
fn run_captured_complete(
    cmd: &str,
    args: &[&str],
    timeout: Duration,
    stdin: Option<&str>,
    cwd: Option<&Path>,
) -> Result<CapturedRun, String> {
    run_captured_up_to(cmd, args, timeout, stdin, cwd, VERSION_PROBE_OUTPUT_BYTES)
}

/// [`run_captured_with`] for a caller that judges the whole output: output
/// over `limit`, a read error or stdout that is not UTF-8 is an error, never
/// a shortened or altered answer.
fn run_captured_up_to(
    cmd: &str,
    args: &[&str],
    timeout: Duration,
    stdin: Option<&str>,
    cwd: Option<&Path>,
    limit: usize,
) -> Result<CapturedRun, String> {
    let (run, loss) = run_captured_with(cmd, args, timeout, stdin, cwd, limit)?;
    if let Some(error) = loss.error {
        return Err(format!("its output could not be read completely: {error}"));
    }
    if loss.stdout_dropped > 0 || loss.stderr_dropped > 0 {
        return Err(format!(
            "it printed more than {} KiB on a stream, so its output was not judged",
            limit / 1024
        ));
    }
    if !loss.stdout_utf8 {
        return Err("its output is not UTF-8".to_string());
    }
    Ok(run)
}

/// Run `cmd`, killing its process tree after `timeout`, and capture how it
/// ended, keeping the last `limit` bytes of each stream. With `stdin` the
/// child reads that text (otherwise it inherits doctor's stdin); with `cwd`
/// it runs there. `Err` means it did not start or did not finish in time.
fn run_captured_with(
    cmd: &str,
    args: &[&str],
    timeout: Duration,
    stdin: Option<&str>,
    cwd: Option<&Path>,
    limit: usize,
) -> Result<(CapturedRun, CaptureLoss), String> {
    let mut command = crate::git::process(cmd);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if cmd == "gh" {
        // Doctor reads the repository `origin` names on github.com: GH_HOST
        // is set to it, so neither an inherited GH_HOST nor `gh`'s own
        // default host can answer for another one, and GH_REPO is removed
        // (review of PR 700).
        command.env("GH_HOST", "github.com").env_remove("GH_REPO");
    }
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    // The child leads its own group, owned here: every path below ends the
    // group before the child is reaped, and the watcher ends it if doctor
    // is killed first (TSK-327).
    let mut owner =
        crate::git::owned::GroupOwner::prepare(&mut command).map_err(|error| error.to_string())?;
    // The input is written from its own thread (`git::spawn_with_input_stopping`),
    // so an answer larger than a pipe cannot block the write and with it the
    // timeout below. A child that exits without reading closes the pipe; its
    // exit status, not this write, is the result, and a killed child ends the
    // write the same way. The write must also finish by the deadline: a
    // descendant that keeps the pipe open and never reads would leave it
    // blocked, so the tree is stopped and the run times out.
    let (mut child, writer) = match stdin {
        Some(text) => {
            crate::git::spawn_with_input_stopping(&mut command, text.as_bytes().to_vec(), |child| {
                owner.spawned(child);
                terminate_process_tree(&mut owner, child);
            })
            .map(|(child, writer)| (child, Some(writer)))
            .map_err(|error| error.to_string())?
        }
        // No input: the child inherits doctor's stdin, as documented above.
        None => (command.spawn().map_err(|error| error.to_string())?, None),
    };
    owner.spawned(&child);
    let stdout = child
        .stdout
        .take()
        .map(|pipe| spawn_probe_reader(pipe, limit));
    let stderr = child
        .stderr
        .take()
        .map(|pipe| spawn_probe_reader(pipe, limit));
    let started = Instant::now();
    // The child's exit, observed without reaping it, so the group it leads
    // is ended before it is reaped.
    loop {
        match crate::git::remote_query::has_exited(&mut child) {
            Ok(true) => break,
            Ok(false) if started.elapsed() < timeout => std::thread::sleep(VERSION_PROBE_POLL),
            outcome => {
                terminate_process_tree(&mut owner, &mut child);
                let _ = child.wait();
                return Err(match outcome {
                    Err(error) => error.to_string(),
                    Ok(_) => probe_timeout_message(timeout),
                });
            }
        }
    }
    let stdout = receive_probe_reader(stdout, started, timeout).map_err(|error| {
        terminate_process_tree(&mut owner, &mut child);
        let _ = child.wait();
        if error == "timed out" {
            probe_timeout_message(timeout)
        } else {
            error
        }
    })?;
    let stderr = receive_probe_reader(stderr, started, timeout).map_err(|error| {
        terminate_process_tree(&mut owner, &mut child);
        let _ = child.wait();
        if error == "timed out" {
            probe_timeout_message(timeout)
        } else {
            error
        }
    })?;
    if let Some(writer) = writer {
        while !writer.is_finished() {
            if started.elapsed() >= timeout {
                terminate_process_tree(&mut owner, &mut child);
                let _ = child.wait();
                return Err(probe_timeout_message(timeout));
            }
            std::thread::sleep(VERSION_PROBE_POLL);
        }
    }
    // Whatever is left of the child's group ends before it is reaped.
    owner.signal();
    let status = child.wait().map_err(|error| error.to_string())?;
    let loss = CaptureLoss {
        stdout_dropped: stdout.dropped,
        stderr_dropped: stderr.dropped,
        error: stdout.error.or(stderr.error),
        stdout_utf8: std::str::from_utf8(&stdout.bytes).is_ok(),
    };
    Ok((
        CapturedRun {
            code: status.code(),
            stdout: String::from_utf8_lossy(&stdout.bytes).to_string(),
            stderr: String::from_utf8_lossy(&stderr.bytes).to_string(),
        },
        loss,
    ))
}

fn probe_timeout_message(timeout: Duration) -> String {
    format!(
        "timed out after {} ms",
        u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX)
    )
}

/// End the child's whole group (its owner's watcher keeps the id reserved
/// until then) and kill the child, without reaping it.
fn terminate_process_tree(
    owner: &mut crate::git::owned::GroupOwner,
    child: &mut std::process::Child,
) {
    owner.signal();
    #[cfg(windows)]
    {
        // Spawn without waiting so an unavailable or wedged helper cannot
        // extend the probe deadline. The direct-child kill below is immediate.
        let _ = std::process::Command::new("taskkill.exe")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    let _ = child.kill();
}

fn spawn_probe_reader<R: Read + Send + 'static>(
    mut pipe: R,
    limit: usize,
) -> std::sync::mpsc::Receiver<ProbeCapture> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut retained = Vec::with_capacity(limit.min(VERSION_PROBE_OUTPUT_BYTES));
        let mut dropped = 0;
        let mut error = None;
        let mut chunk = [0_u8; 8192];
        loop {
            let read = match pipe.read(&mut chunk) {
                Ok(read) => read,
                Err(read_error) if read_error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(read_error) => {
                    error = Some(read_error.to_string());
                    break;
                }
            };
            if read == 0 {
                break;
            }
            retained.extend_from_slice(&chunk[..read]);
            if retained.len() > limit {
                let excess = retained.len() - limit;
                retained.drain(..excess);
                dropped += excess;
            }
        }
        let _ = sender.send(ProbeCapture {
            bytes: retained,
            dropped,
            error,
        });
    });
    receiver
}

fn receive_probe_reader(
    receiver: Option<std::sync::mpsc::Receiver<ProbeCapture>>,
    started: Instant,
    timeout: Duration,
) -> Result<ProbeCapture, String> {
    let receiver = receiver.ok_or_else(|| "version probe output was not piped".to_string())?;
    let remaining = timeout.saturating_sub(started.elapsed());
    receiver
        .recv_timeout(remaining)
        .map_err(|error| match error {
            std::sync::mpsc::RecvTimeoutError::Timeout => "timed out".to_string(),
            std::sync::mpsc::RecvTimeoutError::Disconnected => {
                "version probe output capture failed".to_string()
            }
        })
}

/// Walk a directory tree and validate JSON files, recording paths relative
/// to `dir` for any that fail to parse.
fn walk_json_files(dir: &Path, invalid: &mut Vec<String>) -> Result<(), std::io::Error> {
    walk_json_files_inner(dir, dir, invalid)
}

fn walk_json_files_inner(
    root: &Path,
    dir: &Path,
    invalid: &mut Vec<String>,
) -> Result<(), std::io::Error> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if std::fs::metadata(&path)?.is_dir() {
            walk_json_files_inner(root, &path, invalid)?;
        } else if path.extension().is_some_and(|ext| ext == "json") {
            // Shown to a person (OS text rule, issue 79).
            let rel = crate::git::display_key(&crate::portable_path::slashed(
                path.strip_prefix(root).unwrap_or(&path),
            ));
            match crate::bounded_file::read_regular(&path) {
                Ok(data) => {
                    if serde_json::from_slice::<serde_json::Value>(&data).is_err() {
                        invalid.push(rel);
                    }
                }
                Err(e) => {
                    invalid.push(format!("{rel}: {e}"));
                }
            }
        }
    }
    Ok(())
}

fn check_permissions(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let config_dir = PathBuf::from(&opts.project_dir).join(".codeflow");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only a proven missing .codeflow skips the check; a dangling link
        // or an unreadable path reaches the metadata read and fails.
        if !matches!(crate::absence::proven_absent(&config_dir), Ok(true)) {
            let meta = match std::fs::metadata(&config_dir) {
                Ok(meta) => meta,
                Err(error) => {
                    return CheckResult {
                        name: "permissions".into(),
                        status: Status::Fail,
                        message: format!("cannot read .codeflow metadata: {error}"),
                        duration: start.elapsed(),
                    }
                }
            };
            if meta.permissions().mode() & 0o200 == 0 {
                return CheckResult {
                    name: "permissions".into(),
                    status: Status::Fail,
                    message: ".codeflow/ is not writable".into(),
                    duration: start.elapsed(),
                };
            }
        }
    }

    let _ = config_dir; // suppress unused warning on non-unix

    // A full gate also writes its locks and its evidence outside the
    // worktree (TSK-216); in a sandbox those are the writes that fail.
    let sandbox = if sandboxed(opts) {
        format!("; {SANDBOX_NOTE}")
    } else {
        String::new()
    };
    let mut unwritable = if opts.project_dir.is_empty() {
        Vec::new()
    } else {
        crate::testing::gate_guard::unwritable_gate_dirs(
            Path::new(&opts.project_dir),
            opts.codeflow_home.as_deref(),
        )
    };
    // What the project's Codex profiles grant on the same folders (TSK-337
    // AC-6). Reported only: the status stays the write probe's, because a
    // builder seat's launch also carries the lock grant and doctor
    // --preflight runs that check under the real profile.
    let codex = if opts.project_dir.is_empty() {
        String::new()
    } else {
        let home = opts.env("HOME").map(PathBuf::from);
        codex_gate_grants(Path::new(&opts.project_dir), home.as_deref())
            .map(|report| format!("; {report}"))
            .unwrap_or_default()
    };
    let in_codex = opts
        .env("CODEX_SANDBOX")
        .is_some_and(|value| !value.is_empty());
    // In a Codex seat the check names what a builder seat can and cannot do
    // (TSK-1156), so the seat reads its limits before it hits one.
    let limits = builder_limits_note(in_codex);
    let by_design = evidence_seat(opts, in_codex).map_or_else(String::new, |seat| {
        evidence_by_design(opts.codeflow_home.as_deref(), &mut unwritable, seat)
    });
    if !unwritable.is_empty() {
        let paths: Vec<String> = unwritable
            .iter()
            .map(|(dir, _)| format!("`{}`", crate::git::display_path(dir)))
            .collect();
        let errors: Vec<String> = unwritable
            .iter()
            .map(|(dir, error)| {
                format!(
                    "{}: {}",
                    crate::git::display_path(dir),
                    crate::git::display_line(&error.to_string())
                )
            })
            .collect();
        let step = if in_codex {
            &remedy::DOCTOR_GATE_DIRS_CODEX
        } else {
            &remedy::DOCTOR_GATE_DIRS
        };
        return CheckResult {
            name: "permissions".into(),
            status: Status::Warn(step.with(&[("paths", &paths.join(", "))])),
            message: format!(
                "the gate lock directories (essential and full gates) or the evidence directory (full gates only) cannot be written, so `codeflow test --mode essential` or `--mode full` refuses or fails here ({}){sandbox}{by_design}{limits}{codex}",
                errors.join("; ")
            ),
            duration: start.elapsed(),
        };
    }

    let writable = if by_design.is_empty() {
        "the essential and full gate lock and evidence directories are writable"
    } else {
        "the gate lock directories are writable, so `codeflow reserve` and quick-mode heavy targets can run here"
    };
    CheckResult {
        name: "permissions".into(),
        status: Status::Pass,
        message: format!("file permissions correct; {writable}{sandbox}{by_design}{limits}{codex}"),
        duration: start.elapsed(),
    }
}

/// The sandbox this runs in where the evidence folder is unwritable by
/// design: a Codex seat, else the Claude Code sandbox; `None` outside both.
fn evidence_seat(opts: &Options, in_codex: bool) -> Option<&'static str> {
    if in_codex {
        Some("a Codex seat")
    } else {
        sandboxed(opts).then_some("the Claude Code sandbox")
    }
}

/// No Codex seat (TSK-337 AC-5) and no sandboxed Claude session (TSK-1044
/// AC-4) is granted the gate evidence folder, and only a full gate copies
/// its record there (`testing/gate.rs`, the `effective_mode == "full"`
/// copy); quick and essential runs keep theirs under the worktree. So inside
/// either sandbox an unwritable evidence folder under `home` is taken out of
/// `unwritable` and reported instead, as this note naming `seat`, stating
/// what is refused and not who must run what (TSK-1156); nothing when it
/// was writable.
fn evidence_by_design(
    home: Option<&Path>,
    unwritable: &mut Vec<(PathBuf, std::io::Error)>,
    seat: &str,
) -> String {
    let Some(evidence) = home.map(|home| home.join(crate::testing::gate_guard::HOME_EVIDENCE_DIR))
    else {
        return String::new();
    };
    if !unwritable.iter().any(|(dir, _)| *dir == evidence) {
        return String::new();
    }
    unwritable.retain(|(dir, _)| *dir != evidence);
    format!(
        "; `{}` is not writable in {seat}: only a full gate copies its record there, so quick and essential gates are not stopped (a grant on it is the operator's decision)",
        crate::git::display_path(&evidence)
    )
}

/// What a Codex builder seat can and cannot do under the shipped `cf-builder`
/// profile (TSK-1156), named by `codeflow doctor --preflight` and
/// `--check permissions`. It states the refusals, not who must work around
/// them; the git config probe in `doctor --builder-write-probe` observes the
/// second sentence's first item live.
pub const BUILDER_SEAT_LIMITS: &str = "shipped defaults, not measured for this seat (the measured results own what it can do; an adopter may have changed the profile); can: write its worktree, commit, create and push branches, claim a task (`codeflow work claim` writes no git config), take the gate lock folders, and run `codeflow reserve`, quick and essential gates; cannot: write the shared git config file (so `git config`, `git push -u` and `git branch -m` of a branch that has tracking settings are refused) or ~/.codeflow/gate-runs (only a full run copies its record there; quick and essential runs keep theirs under the worktree); a grant on either is the operator's decision";

/// The note naming a builder seat's limits, for a check run in a Codex seat.
fn builder_limits_note(in_codex: bool) -> String {
    if in_codex {
        format!("; for a Codex builder seat under the {BUILDER_SEAT_LIMITS}")
    } else {
        String::new()
    }
}

/// The two home folders a gate writes, under the home folder.
const CODEX_GATE_GRANTS: [&str; 2] = [".codeflow/locks", ".codeflow/gate-runs"];

/// What one Codex profile's filesystem entries say about one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodexGrant {
    Write,
    NotWrite,
    /// A pattern or special path that may cover the folder, which doctor
    /// does not resolve.
    Unresolved,
}

/// What `entries`, a profile's filesystem table with its `extends` chain
/// merged in, grant on `~/<folder>` (TSK-337). The most specific entry that
/// covers the folder decides: the folder itself or an ancestor, as a `~`
/// path or, when `home` is known, an absolute path. An entry that may cover
/// the folder but that doctor does not resolve (a special `:` path, a
/// pattern under the folder or an ancestor, or an absolute path when `home`
/// is unknown) leaves it unresolved. Workspace-relative entries never cover
/// a home folder.
fn codex_grant(
    entries: &BTreeMap<String, String>,
    folder: &str,
    home: Option<&Path>,
) -> CodexGrant {
    let tilde = Path::new("~").join(folder);
    let absolute = home.map(|home| home.join(folder));
    // Whether a folder `dir` (a `~` or absolute path) is the target, an
    // ancestor of it or inside it; `None` when that needs an unknown home.
    let related = |dir: &Path, below: bool| -> Option<bool> {
        let target = if dir.starts_with("~") {
            tilde.as_path()
        } else {
            absolute.as_deref()?
        };
        Some(target.starts_with(dir) || below && dir.starts_with(target))
    };
    let depth_of = |dir: &Path| -> usize {
        let count = dir.components().count();
        match (dir.starts_with("~"), home) {
            (true, Some(home)) => count + home.components().count() - 1,
            _ => count,
        }
    };
    let mut best: Option<(usize, bool)> = None;
    for (key, value) in entries {
        if key.starts_with(':') {
            return CodexGrant::Unresolved;
        }
        if !(key == "~" || key.starts_with("~/") || key.starts_with('/')) {
            continue;
        }
        if let Some(at) = key.find(['*', '?', '[', '{']) {
            let literal = &key[..at];
            let dir = match literal.rfind('/') {
                Some(0) => "/",
                Some(slash) => &literal[..slash],
                None => literal,
            };
            if related(Path::new(dir), true) != Some(false) {
                return CodexGrant::Unresolved;
            }
            continue;
        }
        let dir = Path::new(key.as_str());
        match related(dir, false) {
            None => return CodexGrant::Unresolved,
            Some(false) => {}
            Some(true) => {
                let depth = depth_of(dir);
                if best.is_none_or(|(deepest, _)| depth > deepest) {
                    best = Some((depth, value == "write"));
                }
            }
        }
    }
    match best {
        Some((_, true)) => CodexGrant::Write,
        _ => CodexGrant::NotWrite,
    }
}

/// What the `cf-builder` and `cf-guard` profiles in `.codex/config.toml`
/// grant on the gate's home folders, following `extends` within the file
/// (TSK-337 AC-6). `None` when the file is absent or defines neither
/// profile. This reads configuration; the effective boundary of a seat is
/// what `codeflow doctor --preflight` observes.
fn codex_gate_grants(project: &Path, home: Option<&Path>) -> Option<String> {
    let path = project.join(".codex/config.toml");
    let text = crate::bounded_file::read_regular_to_string(&path).ok()?;
    let Ok(config) = text.parse::<toml::Table>() else {
        return Some("Codex profiles: unavailable: .codex/config.toml is not valid TOML".into());
    };
    let profiles = config.get("permissions").and_then(toml::Value::as_table)?;
    let grants = |name: &str| -> Option<Vec<CodexGrant>> {
        profiles.get(name)?;
        // The profile and its `extends` chain; an entry of a profile nearer
        // `name` replaces its parent's.
        let mut chain = Vec::new();
        let mut current = Some(name.to_string());
        let mut seen = std::collections::BTreeSet::new();
        while let Some(profile) = current.take() {
            if !seen.insert(profile.clone()) {
                break;
            }
            let table = profiles.get(&profile).and_then(toml::Value::as_table);
            chain.push(table);
            current = table
                .and_then(|table| table.get("extends"))
                .and_then(toml::Value::as_str)
                .map(str::to_string);
        }
        let mut entries = BTreeMap::new();
        for table in chain.into_iter().rev().flatten() {
            let filesystem = table.get("filesystem").and_then(toml::Value::as_table);
            for (key, value) in filesystem.into_iter().flatten() {
                if let Some(value) = value.as_str() {
                    entries.insert(key.clone(), value.to_string());
                }
            }
        }
        Some(
            CODEX_GATE_GRANTS
                .iter()
                .map(|folder| codex_grant(&entries, folder, home))
                .collect(),
        )
    };
    let describe = |name: &str, grants: Option<&Vec<CodexGrant>>| {
        let Some(grants) = grants else {
            return format!("{name} is not defined");
        };
        let named = |wanted: CodexGrant| -> Vec<String> {
            CODEX_GATE_GRANTS
                .iter()
                .zip(grants)
                .filter(|(_, grant)| **grant == wanted)
                .map(|(folder, _)| format!("~/{folder}"))
                .collect()
        };
        let mut parts = Vec::new();
        let written = named(CodexGrant::Write);
        if !written.is_empty() {
            parts.push(format!("writes {}", written.join(" and ")));
        }
        let not_written = named(CodexGrant::NotWrite);
        if !not_written.is_empty() {
            parts.push(format!("does not write {}", not_written.join(" or ")));
        }
        let unresolved = named(CodexGrant::Unresolved);
        if !unresolved.is_empty() {
            parts.push(format!(
                "has an entry that may cover {} and that doctor does not resolve",
                unresolved.join(" and ")
            ));
        }
        format!("{name} {}", parts.join(", "))
    };
    let builder = grants("cf-builder");
    let guard = grants("cf-guard");
    if builder.is_none() && guard.is_none() {
        return None;
    }
    let mut report = format!(
        "Codex profiles in .codex/config.toml: {}; {}",
        describe("cf-builder", builder.as_ref()),
        describe("cf-guard", guard.as_ref())
    );
    if builder
        .as_ref()
        .is_some_and(|grants| grants[0] != CodexGrant::Write)
    {
        report.push_str(
            " (the shipped cf-builder writes ~/.codeflow/locks; a builder seat still gets it from its launch override, and `codeflow update` restores the shipped profile)",
        );
    }
    if [&builder, &guard]
        .into_iter()
        .flatten()
        .any(|grants| grants[1] != CodexGrant::NotWrite)
    {
        report.push_str(
            " (the shipped profiles leave ~/.codeflow/gate-runs unwritable; only a full run copies its record there)",
        );
    }
    Some(report)
}

/// Claude Code sets `SANDBOX_RUNTIME` in the commands its sandbox runs.
fn sandboxed(opts: &Options) -> bool {
    opts.env("SANDBOX_RUNTIME")
        .is_some_and(|value| !value.is_empty() && value != "0")
}

/// Reported context only: the marker says a sandbox launched the command,
/// not which restrictions apply or why a probe failed.
const SANDBOX_NOTE: &str = "SANDBOX_RUNTIME is set, so this likely runs in the Claude Code sandbox";

/// The first non-empty line of a probe's output, for quoting.
fn first_line(output: &str) -> &str {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no output")
}

/// The HTTP status code `curl -w '%{http_code}'` printed, when it printed
/// one (`000` means no response).
fn http_status(output: &str) -> Option<u16> {
    output.parse().ok().filter(|code| *code != 0)
}

fn check_network(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let warn = |message: String, remedy: remedy::Remedy| CheckResult {
        name: "network".into(),
        status: Status::Warn(remedy),
        message,
        duration: start.elapsed(),
    };

    // The Claude Code sandbox carries traffic through its proxy and gives
    // no direct DNS, so there the probe is an HTTPS request, which the
    // proxy carries as it carries every other tool's (TSK-216).
    if sandboxed(opts) {
        if opts.do_look_path("curl").is_err() {
            return warn(
                format!("`curl` not found; skipping connectivity probe; {SANDBOX_NOTE}"),
                remedy::DOCTOR_TOOL_MISSING
                    .with(&[("tool", "the `curl` tool"), ("check", "network")]),
            );
        }
        // The status line decides: a proxy refusal or an upstream error
        // still exits 0 without `--fail`.
        return match opts.do_exec(
            "curl",
            &[
                "-sS",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--max-time",
                "5",
                "https://github.com",
            ],
        ) {
            Ok(out) => match http_status(&out) {
                Some(code @ 200..=399) => CheckResult {
                    name: "network".into(),
                    status: Status::Pass,
                    message: format!(
                        "network connectivity OK over HTTPS (github.com answered HTTP {code}); {SANDBOX_NOTE}"
                    ),
                    duration: start.elapsed(),
                },
                Some(code) => warn(
                    format!(
                        "HTTPS request to github.com answered HTTP {code}, so connectivity is not confirmed; {SANDBOX_NOTE}"
                    ),
                    remedy::DOCTOR_NETWORK.remedy(),
                ),
                None => warn(
                    format!(
                        "HTTPS request to github.com returned no HTTP status ({}); {SANDBOX_NOTE}",
                        first_line(&out)
                    ),
                    remedy::DOCTOR_NETWORK.remedy(),
                ),
            },
            Err(error) => warn(
                format!(
                    "HTTPS request to github.com failed ({}); {SANDBOX_NOTE}",
                    first_line(&error)
                ),
                remedy::DOCTOR_NETWORK.remedy(),
            ),
        };
    }

    // The probe is `host`. If it isn't installed we cannot infer offline from its
    // absence — say so and skip, rather than implying the network is down.
    if opts.do_look_path("host").is_err() {
        return warn(
            "`host` not found; skipping connectivity probe".into(),
            remedy::DOCTOR_TOOL_MISSING.with(&[("tool", "the `host` tool"), ("check", "network")]),
        );
    }

    match opts.do_exec("host", &["-W", "2", "github.com"]) {
        Ok(_) => CheckResult {
            name: "network".into(),
            status: Status::Pass,
            message: "network connectivity OK".into(),
            duration: start.elapsed(),
        },
        Err(_) => warn(
            "network connectivity check failed (offline?)".into(),
            remedy::DOCTOR_NETWORK.remedy(),
        ),
    }
}

/// Bidirectional cross-family seat readiness (ADR-0023, ADR-0077). Optional
/// by design, so a missing prerequisite warns, never fails. Every
/// cross-family seat is the other family's interactive CLI in a Herdr tab,
/// with tmux as the last fallback when no Herdr server is reachable; the
/// official Codex plugin is an optional fallback on a Claude Code host, so it
/// is reported and never required. This check verifies inspectable
/// prerequisites only: live account/tool access and a reachable Herdr server
/// still need an interactive canary for each seat. `agy` is informational
/// because it has no sanctioned interactive lane.
fn check_delegates(opts: &Options) -> CheckResult {
    let start = Instant::now();

    let agy_note = if opts.do_look_path("agy").is_ok() {
        "; agy present (not a delegate tier — no sanctioned interactive lane)"
    } else {
        ""
    };

    // Gaps this machine can close on its own, and a sign-in, which only
    // the operator's own account can close.
    let mut gaps = Vec::new();
    let mut signed_out = false;
    // The shipped presets deny reading the Codex auth file in the sandbox,
    // so there a failed status that does not say "not logged in" leaves the
    // sign-in unconfirmed (TSK-216); it is quoted, never explained.
    let mut auth_unseen: Option<String> = None;
    let mut plugin_note = "";

    match opts.do_look_path("codex") {
        Ok(codex_bin) => {
            if let Err(error) = opts.do_exec(&codex_bin, &["login", "status"]) {
                if sandboxed(opts) && !error.to_ascii_lowercase().contains("not logged in") {
                    auth_unseen = Some(first_line(&error).to_string());
                } else {
                    signed_out = true;
                }
            }
            if opts.do_exec(&codex_bin, &["mcp", "list"]).is_err() {
                gaps.push("Codex MCP inventory unavailable (run `codex mcp list`)".to_string());
            }
        }
        Err(_) => gaps.push("codex missing from PATH".to_string()),
    }

    match opts.do_look_path("claude") {
        Ok(claude_bin) => {
            if opts.do_exec(&claude_bin, &["mcp", "list"]).is_err() {
                gaps.push("Claude MCP inventory unavailable (run `claude mcp list`)".to_string());
            }

            match opts
                .do_exec(&claude_bin, &["plugin", "list", "--json"])
                .and_then(|json| codex_plugin_enabled(&json))
            {
                Ok(true) => plugin_note = "; the optional Codex plugin fallback is enabled",
                Ok(false) => {}
                Err(error) => {
                    gaps.push(format!("cannot read optional Codex plugin state: {error}"));
                }
            }
        }
        Err(_) => gaps.push("claude missing from PATH".to_string()),
    }

    // Herdr hosts every seat; tmux is the last fallback (ADR-0077).
    if opts.do_look_path("herdr").is_err() {
        if opts.do_look_path("tmux").is_ok() {
            gaps.push("herdr missing from PATH (seats fall back to tmux)".to_string());
        } else {
            gaps.push("herdr and tmux missing from PATH (no seat host)".to_string());
        }
    }

    if let (Some(error), true) = (&auth_unseen, gaps.is_empty()) {
        return CheckResult {
            name: "delegates".into(),
            status: Status::Note(remedy::DOCTOR_SANDBOX_UNSEEN.with(&[
                ("check", "delegates"),
                ("what", "the Codex sign-in"),
            ])),
            message: format!(
                "Claude↔Codex prerequisites present; the Codex sign-in is unconfirmed: `codex login status` failed ({error}), and the settings preset denies sandboxed commands the Codex auth file; {SANDBOX_NOTE}{plugin_note}{agy_note}"
            ),
            duration: start.elapsed(),
        };
    }
    if let Some(error) = &auth_unseen {
        gaps.push(format!(
            "Codex sign-in unconfirmed: `codex login status` failed ({error}); run `codeflow doctor --check delegates` outside the sandbox"
        ));
    }

    if gaps.is_empty() && !signed_out {
        CheckResult {
            name: "delegates".into(),
            status: Status::Pass,
            message: format!(
                "Claude↔Codex bidirectional prerequisites present (Codex auth/MCP + Claude MCP + herdr); retain live interactive canaries and check the Herdr server with `herdr status server`. Grok-hosted Claude/Codex seats are not claimed complete by this check{plugin_note}{agy_note}"
            ),
            duration: start.elapsed(),
        }
    } else {
        let remedy = if gaps.is_empty() {
            remedy::DOCTOR_DELEGATES_SIGN_IN.remedy()
        } else {
            remedy::DOCTOR_DELEGATES.remedy()
        };
        if signed_out {
            gaps.push("Codex auth unavailable (run `codex login`)".to_string());
        }
        CheckResult {
            name: "delegates".into(),
            status: Status::Warn(remedy),
            message: format!(
                "cross-vendor delegation is partially unavailable (optional): {}. Verify Claude auth with an interactive TTY canary; status output alone is not authoritative{plugin_note}{agy_note}",
                gaps.join("; ")
            ),
            duration: start.elapsed(),
        }
    }
}

fn codex_plugin_enabled(json: &str) -> Result<bool, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("cannot parse plugin inventory: {error}"))?;
    let plugins = value.as_array().ok_or("plugin inventory is not an array")?;
    Ok(plugins.iter().any(|plugin| {
        plugin.get("id").and_then(serde_json::Value::as_str) == Some("codex@openai-codex")
            && plugin.get("enabled").and_then(serde_json::Value::as_bool) == Some(true)
    }))
}

fn check_delegate_roundtrip(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let fail = |message: String| CheckResult {
        name: "delegate-roundtrip".into(),
        status: Status::Fail,
        message,
        duration: start.elapsed(),
    };
    let Ok(codeflow_bin) = opts.do_look_path("codeflow") else {
        return fail("codeflow binary not found in PATH".to_string());
    };
    let root = std::env::temp_dir().join(format!("codeflow-doctor-{}", ulid::Ulid::new()));
    if let Err(error) = create_private_roundtrip_root(&root) {
        return fail(format!("cannot create round-trip workspace: {error}"));
    }
    let state = root.join("state");
    let prompt = root.join("prompt.txt");
    if let Err(error) = std::fs::write(&prompt, b"doctor delegate round trip") {
        let _ = std::fs::remove_dir_all(&root);
        return fail(format!("cannot create round-trip prompt: {error}"));
    }
    // OS text rule (issue 79): the paths are handed to a command as text, so
    // a temporary folder that is not valid UTF-8 fails the check, not lossily.
    let (Some(state), Some(prompt)) = (state.to_str(), prompt.to_str()) else {
        let _ = std::fs::remove_dir_all(&root);
        return fail("the temporary folder is not valid UTF-8".to_string());
    };
    let context = DelegateDoctorContext {
        opts,
        binary: &codeflow_bin,
        state: state.to_string(),
        prompt: prompt.to_string(),
    };
    let result = context.run();
    let _ = std::fs::remove_dir_all(&root);

    match result {
        Ok(()) => CheckResult {
            name: "delegate-roundtrip".into(),
            status: Status::Pass,
            message: "schema-v2 init → ready → arm → accepted → terminal round trip passed".into(),
            duration: start.elapsed(),
        },
        Err(error) => fail(error),
    }
}

fn create_private_roundtrip_root(root: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    let mut root_builder = std::fs::DirBuilder::new();
    #[cfg(not(unix))]
    let root_builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        root_builder.mode(0o700);
    }
    root_builder.create(root)
}

struct DelegateDoctorContext<'a> {
    opts: &'a Options,
    binary: &'a str,
    state: String,
    prompt: String,
}

impl DelegateDoctorContext<'_> {
    const PROMPT_ID: &'static str = "123e4567-e89b-12d3-a456-426614174000";

    fn run(&self) -> Result<(), String> {
        self.ready()?;
        self.turn()
    }

    fn ready(&self) -> Result<(), String> {
        self.step(
            &[
                "delegate",
                "init",
                "--run-id",
                "doctor",
                "--state-dir",
                &self.state,
            ],
            "",
            "init",
        )?;
        self.step(
            &[
                "hook",
                "delegate-turn",
                "--run-id",
                "doctor",
                "--state-dir",
                &self.state,
            ],
            r#"{"hook_event_name":"SessionStart","source":"startup","session_id":"doctor-session","cwd":"/tmp"}"#,
            "ready hook",
        )?;
        self.step(
            &[
                "delegate",
                "wait",
                "--run-id",
                "doctor",
                "--state-dir",
                &self.state,
                "--until",
                "ready",
                "--timeout-seconds",
                "1",
            ],
            "",
            "ready wait",
        )
    }

    fn turn(&self) -> Result<(), String> {
        self.step(
            &[
                "delegate",
                "arm",
                "--run-id",
                "doctor",
                "--state-dir",
                &self.state,
                "--turn-id",
                "turn-1",
                "--prompt-file",
                &self.prompt,
            ],
            "",
            "arm",
        )?;
        let accepted = format!(
            r#"{{"hook_event_name":"UserPromptSubmit","session_id":"doctor-session","prompt_id":"{}","prompt":"doctor delegate round trip"}}"#,
            Self::PROMPT_ID
        );
        self.hook_and_wait(&accepted, "accepted", "accepted hook")?;
        let terminal = format!(
            r#"{{"hook_event_name":"Stop","session_id":"doctor-session","prompt_id":"{}","last_assistant_message":"round trip complete"}}"#,
            Self::PROMPT_ID
        );
        self.hook_and_wait(&terminal, "terminal", "terminal hook")
    }

    fn hook_and_wait(&self, payload: &str, until: &str, stage: &str) -> Result<(), String> {
        self.step(
            &[
                "hook",
                "delegate-turn",
                "--run-id",
                "doctor",
                "--state-dir",
                &self.state,
            ],
            payload,
            stage,
        )?;
        self.step(
            &[
                "delegate",
                "wait",
                "--run-id",
                "doctor",
                "--state-dir",
                &self.state,
                "--turn-id",
                "turn-1",
                "--until",
                until,
                "--timeout-seconds",
                "1",
            ],
            "",
            &format!("{until} wait"),
        )
    }

    fn step(&self, args: &[&str], stdin: &str, stage: &str) -> Result<(), String> {
        exec_doctor_step(self.opts, self.binary, args, stdin, stage)
    }
}

fn exec_doctor_step(
    opts: &Options,
    binary: &str,
    args: &[&str],
    stdin: &str,
    stage: &str,
) -> Result<(), String> {
    opts.do_exec_stdin(binary, args, stdin)
        .map(|_| ())
        .map_err(|error| format!("schema-v2 round trip failed at {stage}: {}", error.trim()))
}

/// Repository structural integrity (ADR-0007). Two failure signatures, both
/// reproduced from a `gh pr merge --delete-branch` / worktree mishap:
///
/// 1. `core.bare = true` on a repo that still has a working tree — the root
///    checkout got flipped to bare; remedy `git config core.bare false`.
/// 2. A protected branch checked out in a non-root (linked) worktree —
///    remedy: switch that worktree to its feature branch.
///
/// Passes when every input is proven; unreadable repository evidence fails.
///
/// A file the process is refused is named here too, on every outcome, so a
/// sandbox's refusal is never read as damage (see [`crate::git::unreadable`]).
fn check_repo_integrity(opts: &Options) -> CheckResult {
    let mut result = check_repo_layout(opts);
    let here = if opts.project_dir.is_empty() {
        "."
    } else {
        opts.project_dir.as_str()
    };
    let Ok(repo) = git2::Repository::open(here) else {
        return result;
    };
    let found = crate::git::unreadable::scan(&repo);
    for line in found.report_lines() {
        result.message.push_str("\n      ");
        result.message.push_str(&line);
    }
    if found.needs_action() && result.status == Status::Pass {
        result.status = Status::Warn(crate::remedy::DOCTOR_ROOT_CHECKOUT.remedy());
    }
    result
}

/// The bare state, linked worktrees and root checkout of the repository.
fn check_repo_layout(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let pass = |msg: &str| CheckResult {
        name: "repo-integrity".into(),
        status: Status::Pass,
        message: msg.into(),
        duration: start.elapsed(),
    };
    let fail = |msg: String| CheckResult {
        name: "repo-integrity".into(),
        status: Status::Fail,
        message: msg,
        duration: start.elapsed(),
    };

    // Signal 1: core.bare on a repo that still holds a working tree. A working
    // checkout keeps its git dir under `.git`; a genuinely bare repo has none.
    let is_bare = match opts.do_exec(
        "git",
        &[
            "-C",
            opts.project_dir.as_str(),
            "rev-parse",
            "--is-bare-repository",
        ],
    ) {
        Ok(value) => value.strip_suffix('\n').unwrap_or(&value) == "true",
        Err(error) => return fail(format!("cannot read repository bare state: {error}")),
    };
    let git_entry = root.join(".git");
    let shown_entry = crate::git::display_path(&git_entry);
    let has_working_tree = is_bare
        && match crate::absence::proven_absent(&git_entry) {
            Ok(absent) => !absent,
            Err(error) => return fail(format!("cannot inspect {shown_entry}: {error}")),
        };
    if has_working_tree {
        return fail(
            "core.bare=true on a repo with a working tree — a merge/worktree mishap flipped it; run `git config core.bare false`".into(),
        );
    }

    // Signal 2: a protected branch checked out in a non-root worktree.
    let policy = match crate::hooks::policy::Policy::load(&root) {
        Ok(policy) => policy.git,
        Err(error) => {
            return fail(format!(
                "cannot read policy: {}",
                crate::git::display_message(&error)
            ))
        }
    };
    let list = match opts.do_exec(
        "git",
        &[
            "-C",
            opts.project_dir.as_str(),
            "worktree",
            "list",
            "--porcelain",
        ],
    ) {
        Ok(list) => list,
        Err(error) => return fail(format!("cannot read linked worktree inventory: {error}")),
    };
    {
        let worktrees = parse_worktree_list(&list);
        // The main (root) worktree is listed first and may hold a protected
        // branch; only linked worktrees (the rest) must not.
        for wt in worktrees.iter().skip(1) {
            if let Some(branch) = &wt.branch {
                if policy.branch_is_protected(branch) {
                    return fail(format!(
                        "protected branch '{branch}' is checked out in a non-root worktree ({}) — switch that worktree to its feature branch",
                        wt.path
                    ));
                }
            }
        }
    }

    // The root checkout: its root branch, and in an umbrella its nested
    // repositories and linked worktrees (TSK-165).
    let here = if opts.project_dir.is_empty() {
        Path::new(".")
    } else {
        root.as_path()
    };
    let (lines, warns) = crate::root_checkout::doctor_lines(here, &policy, &|name| opts.env(name));
    let mut message = if warns {
        "repo layout: not bare, no protected branch in a linked worktree; the root checkout \
         needs attention"
            .to_string()
    } else {
        "repo layout healthy: not bare, no protected branch in a linked worktree".to_string()
    };
    for line in &lines {
        message.push_str("\n      ");
        message.push_str(line);
    }
    if warns {
        CheckResult {
            name: "repo-integrity".into(),
            status: Status::Warn(crate::remedy::DOCTOR_ROOT_CHECKOUT.remedy()),
            message,
            duration: start.elapsed(),
        }
    } else {
        pass(&message)
    }
}

/// One entry parsed from `git worktree list --porcelain`.
struct WorktreeEntry {
    path: String,
    /// Checked-out branch (short name), `None` when detached.
    branch: Option<String>,
}

fn parse_worktree_list(porcelain: &str) -> Vec<WorktreeEntry> {
    let mut out = Vec::new();
    let mut cur: Option<WorktreeEntry> = None;
    for line in porcelain.split('\n') {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(w) = cur.take() {
                out.push(w);
            }
            cur = Some(WorktreeEntry {
                path: path.to_string(),
                branch: None,
            });
        } else if let Some(refname) = line.strip_prefix("branch ") {
            if let Some(w) = cur.as_mut() {
                w.branch = Some(
                    refname
                        .strip_prefix("refs/heads/")
                        .unwrap_or(refname)
                        .to_string(),
                );
            }
        }
    }
    if let Some(w) = cur.take() {
        out.push(w);
    }
    out
}

/// Adopter fit (SPC-013 R-84, R-97, R-115): the effective PR-section level
/// and its origin, a kept PR template's pending decision, and the release
/// backend with any release tool that owns versions. WARN while a decision
/// is pending, while policy provenance is unreadable, or while the release
/// backend and a detected tool disagree; FAIL on unreadable policy or an
/// invalid backend.
fn check_adopter_fit(opts: &Options) -> CheckResult {
    use crate::hooks::adoption;
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let raw = adoption::raw_policy(&root);
    let policy = match crate::hooks::Policy::load(&root) {
        Ok(policy) => policy,
        Err(error) => {
            return CheckResult {
                name: "adopter-fit".into(),
                status: Status::Fail,
                message: format!(
                    "cannot read policy: {}\n      clear it: {}",
                    crate::git::display_message(&error),
                    remedy::DOCTOR_POLICY_DECISION.with(&[(
                        "decision",
                        "repair its syntax and values so the policy can be read",
                    )])
                ),
                duration: start.elapsed(),
            }
        }
    };
    let level = adoption::pr_sections_effective(&raw, &policy.git);
    let mut parts = vec![format!(
        "git.pr_sections effective level {} ({})",
        level.level, level.origin
    )];
    let mut status = Status::Pass;
    if let Err(error) = &raw {
        status = Status::Warn(
            remedy::DOCTOR_POLICY_DECISION
                .with(&[("decision", "make it valid JSON so its provenance reads")]),
        );
        parts.push(format!(
            "policy provenance unreadable ({error}); the configured level stands and any kept PR template mapping is unresolved"
        ));
    }
    if let Some(pending) = adoption::pending_decision(&policy.git) {
        if !status.is_warn() {
            status = Status::Warn(remedy::DOCTOR_POLICY_DECISION.with(&[(
                "decision",
                "`git.pr_section_mapping.decided`: accepted, refused or custom",
            )]));
        }
        parts.push(pending);
    }
    match adoption::release_backend(&root) {
        Ok(backend) => {
            parts.push(format!("release.backend {backend}"));
            if let Some(finding) =
                adoption::release_backend_finding(backend, &adoption::detect_release_tools(&root))
            {
                if !status.is_warn() {
                    status = Status::Warn(remedy::DOCTOR_RELEASE_BACKEND.remedy());
                }
                parts.push(finding.into_string());
            }
        }
        Err(error) => {
            status = Status::Fail;
            parts.push(error);
        }
    }
    CheckResult {
        name: "adopter-fit".into(),
        status,
        message: parts.join("; "),
        duration: start.elapsed(),
    }
}

/// Perimeter honesty (charter section 9): the scaffolded CI workflow is the
/// authoritative, server-enforced perimeter, and branch protection can
/// require it. It installs the `codeflow` release the target branch pins,
/// checksum-verified (SPC-013 R-113, TSK-095), so this describes that pin:
/// the version CI installs, a lowered pin, and an upgrade that carries
/// `codeflow update` before its raised pin has landed (WARN, with the
/// two-step order). An older scaffold's placeholder install step WARNS as an
/// unarmed perimeter, and a CI file without a shipped pinned install left
/// unchanged passes with no claim about the pin (TSK-182). It names the
/// verification mode, the release digests pinned beside the version or the
/// release's `sha256.sum` alone, and warns when a pinned digest table would
/// make the install fail closed (sathyassn/codeflow#47); it says whether a
/// project setup hook is present and sourced (sathyassn/codeflow#46). No CI
/// file at all passes cleanly: the repo opted out or predates the workflow.
/// WARN only, never a block.
fn check_ci_perimeter(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let github = match ci_workflow_dest(&root) {
        Ok(dest) => dest,
        Err(error) => {
            return input_failure(
                "ci-perimeter",
                start,
                &InstalledManifest::path(&root),
                error,
            )
        }
    };
    // The GitHub workflow `init` scaffolds, then the copy-in platform files
    // at the paths their platforms read.
    let mut found = None;
    for dest in [github.as_str(), ".gitlab-ci.yml", "bitbucket-pipelines.yml"] {
        let path = root.join(dest);
        // Only a proven missing file is skipped; a dangling link is read and
        // fails.
        match crate::absence::proven_absent(&path) {
            Ok(true) => continue,
            Err(error) => {
                return CheckResult {
                    name: "ci-perimeter".into(),
                    status: Status::Fail,
                    message: format!("cannot inspect {dest}: {error}"),
                    duration: start.elapsed(),
                }
            }
            Ok(false) => {}
        }
        match crate::bounded_file::read_regular_to_string(&path) {
            Ok(content) => {
                found = Some((dest.to_string(), content));
                break;
            }
            Err(error) => {
                return CheckResult {
                    name: "ci-perimeter".into(),
                    status: Status::Fail,
                    message: format!("cannot read {dest}: {error}"),
                    duration: start.elapsed(),
                }
            }
        }
    }
    let Some((dest, content)) = found else {
        return CheckResult {
            name: "ci-perimeter".into(),
            status: Status::Pass,
            message: "no codeflow CI workflow found (nothing to arm)".into(),
            duration: start.elapsed(),
        };
    };

    if CI_PLACEHOLDER_MARKS
        .iter()
        .any(|mark| content.contains(mark))
    {
        return CheckResult {
            name: "ci-perimeter".into(),
            status: Status::Warn(remedy::DOCTOR_CI_PLACEHOLDER.with(&[("path", &dest)])),
            message: format!(
                "{dest} install step is still the PLACEHOLDER: the CI perimeter is not armed"
            ),
            duration: start.elapsed(),
        };
    }

    // The pin describes what CI runs only for a shipped pinned install left
    // unchanged; for any other install (a source build, its own installer,
    // an edited template) doctor makes no claim (TSK-182).
    let setup = ci_pin::setup_note(&root, &dest, &content);
    if !ci_pin::recognized(&content) {
        return CheckResult {
            name: "ci-perimeter".into(),
            status: Status::Pass,
            message: format!(
                "{dest} does not carry the shipped target-pinned install unchanged, so doctor cannot verify how it installs codeflow, which version that is, or whether its checksum is checked; {setup}"
            ),
            duration: start.elapsed(),
        };
    }

    let pin = ci_pin::report(&root);
    CheckResult {
        name: "ci-perimeter".into(),
        status: pin.status,
        message: format!("{dest}: {}; {setup}", pin.message),
        duration: start.elapsed(),
    }
}

/// The shared id registry (SPC-013 R-10, R-21): damage, ids no ref can
/// place, and the assurance of the host. Reads fetched refs only; it never
/// fetches. The host's assurance is its live rules on the registry branch,
/// read through `gh` with GET calls only when the `origin` is on GitHub
/// (TSK-383).
fn check_id_registry(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let result = |status: Status, message: String| CheckResult {
        name: "id-registry".into(),
        status,
        message,
        duration: start.elapsed(),
    };
    match crate::workgraph::durable_work_tracking_enabled(&root) {
        Ok(true) => {}
        Ok(false) => {
            return result(
                Status::Pass,
                "durable work tracking is off; no registry applies".into(),
            )
        }
        // Whether a registry applies is unknown, so this check refuses to
        // certify it until its state is readable.
        Err(error) => {
            return result(
                Status::Fail,
                format!(
                    "durable-work tracking cannot be determined: {error}\n      clear it: {}",
                    remedy::DOCTOR_TRACKING_UNKNOWN.remedy()
                ),
            )
        }
    }
    let git = crate::ids::Git::new(&root);
    let report = match crate::ids::check::check(&git, None) {
        Ok(report) => report,
        Err(error) => return result(Status::Fail, format!("cannot read the registry: {error}")),
    };
    if !report.blocks.is_empty() {
        return result(Status::Fail, report.blocks.join("; "));
    }
    let mut notes: Vec<String> = report.info.iter().take(1).cloned().collect();
    notes.extend(report.warns.iter().cloned());
    let mut status = if report.warns.is_empty() {
        Status::Pass
    } else {
        Status::Warn(remedy::DOCTOR_ID_REGISTRY.remedy())
    };
    let has_authority = match git.has_remote(crate::ids::AUTHORITY) {
        Ok(present) => present,
        Err(error) => {
            return result(
                Status::Fail,
                format!("cannot read registry authority: {error}"),
            )
        }
    };
    if has_authority {
        let state = match crate::ids::state::load(&git) {
            Ok(state) => state,
            Err(error) => {
                return result(Status::Fail, format!("cannot read registry state: {error}"))
            }
        };
        let last = state
            .last_verified
            .get(crate::ids::AUTHORITY)
            .map_or("none yet".to_string(), |sha| {
                crate::ids::ledger::short(sha).to_string()
            });
        // The live rules decide, whoever created them (TSK-383); the
        // receipt `remote protect` records counts only when they cannot be
        // read.
        let recorded = state.data_profile.contains_key(crate::ids::AUTHORITY);
        let registry = crate::ids::REGISTRY_BRANCH;
        let profile = crate::remote::BranchRule::registry_data_profile();
        let mut unprotected = |note: String| {
            if !status.is_warn() {
                status = Status::Warn(remedy::DOCTOR_REGISTRY_UNPROTECTED.remedy());
            }
            notes.push(note);
        };
        match remote_perimeter::live_branch_rules(opts, registry, &profile) {
            remote_perimeter::LiveRules::Holds(by) => notes.push(format!(
                "host rules on {registry} block force pushes and deletion ({}); last verified tip {last}",
                by.join(", ")
            )),
            remote_perimeter::LiveRules::Lacks(missing) => unprotected(format!(
                "reduced assurance: the live host rules on {registry} do not {} (`codeflow remote protect --branch {registry}` applies them); a rewrite is detected only against the last verified tip ({last})",
                missing.join(" or ")
            )),
            // A failed read is never a pass, whatever the local record says
            // (review of PR 700, finding 2).
            remote_perimeter::LiveRules::Unread(why) => {
                let record = if recorded {
                    "`remote protect` recorded the host rules as applied, but"
                } else {
                    "no host rules are recorded and"
                };
                if !status.is_warn() {
                    status = Status::Warn(remedy::DOCTOR_REGISTRY_UNREAD.remedy());
                }
                notes.push(format!(
                    "reduced assurance: {record} the live rules on {registry} were not read ({why}), so its protection is unverified; a rewrite is detected only against the last verified tip ({last})"
                ));
            }
        }
    }
    result(status, notes.join("; "))
}

/// Where init placed the CI workflow: the installed-file record for the shipped
/// CI asset (robust to a relocated workflow), else the canonical dest.
fn read_installed_manifest(root: &Path) -> Result<InstalledManifest, String> {
    let path = InstalledManifest::path(root);
    if crate::absence::proven_absent(&path).map_err(|error| error.to_string())? {
        return Ok(InstalledManifest::new("0"));
    }
    let bytes = crate::bounded_file::read_regular(&path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn ci_workflow_dest(root: &Path) -> Result<String, String> {
    let installed = read_installed_manifest(root)?;
    Ok(installed
        .files
        .iter()
        .find(|(_, file)| file.src == CI_ASSET_SRC)
        .map_or_else(|| CI_DEFAULT_DEST.to_string(), |(dest, _)| dest.clone()))
}

/// Managed-region drift (charter §4.3.2): WARN when a marker-delimited managed
/// region has been hand-edited inside its `codeflow:managed` markers.
/// `codeflow update` regenerates that block from the shipped asset, so an
/// in-marker edit is silently lost on the next update — surfacing it here is
/// the honest signal. Reuses the installed-file record: the manifest stores a
/// sha256 of each managed region (the pristine shipped block); this recomputes
/// the current block's hash and flags any that no longer match. Content OUTSIDE
/// the markers is project-owned and never compared, and JSON settings merges
/// (no text markers; the record holds the shipped preset's hash, not the
/// on-disk block) are skipped. Unreadable records and managed files fail with
/// a repair remedy; a genuinely absent record keeps the check optional.
fn check_managed_drift(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let pass = |msg: String| CheckResult {
        name: "managed-drift".into(),
        status: Status::Pass,
        message: msg,
        duration: start.elapsed(),
    };

    let installed = match read_installed_manifest(&root) {
        Ok(installed) => installed,
        Err(error) => {
            return input_failure(
                "managed-drift",
                start,
                &InstalledManifest::path(&root),
                error,
            )
        }
    };

    let mut drifted: Vec<String> = Vec::new();
    // The project overrides as this binary computes them from its shipped
    // text and `.codeflow/overrides.toml` (TSK-1302), read once when a block
    // differs from the record. No digest the project wrote is evidence here.
    let mut overridden: Option<Option<crate::scaffold::overrides::Plan>> = None;
    for (dest, file) in &installed.files {
        if file.ownership != Ownership::ManagedRegion {
            continue;
        }
        let path = root.join(dest);
        match crate::absence::proven_absent(&path) {
            Ok(true) => continue, // genuine absence belongs to the presence check
            Ok(false) => {}
            Err(error) => return input_failure("managed-drift", start, &path, error),
        }
        let content = match crate::bounded_file::read_regular_to_string(&path) {
            Ok(content) => content,
            Err(error) => return input_failure("managed-drift", start, &path, error),
        };
        // Marker-delimited regions only (markdown/hash). A JSON settings merge
        // has no text markers, so extraction returns None and it is skipped —
        // its recorded hash is the shipped preset, not the on-disk block.
        let Some(block) = region::extract_block(&content, RegionFormat::Markdown)
            .or_else(|| region::extract_block(&content, RegionFormat::Hash))
        else {
            continue;
        };
        let block_sha = sha256_hex(block.as_bytes());
        if block_sha == file.sha256 {
            continue;
        }
        // A block with project overrides applied is not drift only when it
        // is exactly the shipped block with the declared overrides, as this
        // binary renders and checks them; a refused or unverified override
        // state proves nothing.
        let plan = overridden
            .get_or_insert_with(|| opts.override_plan.and_then(|plan_of| plan_of(&root).ok()));
        let expected = plan
            .as_ref()
            .and_then(|plan| plan.dests.get(dest))
            .and_then(crate::scaffold::overrides::DestPlan::effective_unit);
        if expected.as_deref() != Some(block.as_str()) {
            drifted.push(dest.clone());
        }
    }

    if drifted.is_empty() {
        return pass("no managed-region drift (codeflow blocks match the record)".into());
    }
    CheckResult {
        name: "managed-drift".into(),
        status: Status::Warn(remedy::DOCTOR_MANAGED_DRIFT.remedy()),
        message: format!(
            "{} managed region(s) hand-edited inside codeflow markers; `codeflow update` will regenerate and lose these edits: {}",
            drifted.len(),
            drifted.join(", ")
        ),
        duration: start.elapsed(),
    }
}

/// Consuming-project onboarding health. Standard/full scaffolds intentionally
/// ship explicit placeholders rather than inventing product or architecture
/// facts. Once those documents exist, keep the reminder visible until the
/// project has reconciled them through `/cf-customize`. Minimal installs do not
/// ship the method documents, so absence of both is a clean not-applicable pass.
fn check_customization(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let product = root.join("docs/product.md");
    let architecture = root.join("docs/architecture.md");

    let refused = |error: String| CheckResult {
        name: "customization".into(),
        status: Status::Fail,
        message: format!("cannot read customization inputs: {error}"),
        duration: start.elapsed(),
    };
    // Present unless proven missing: a dangling link is read and refused.
    let exists = |path: &Path| {
        crate::absence::proven_absent(path)
            .map(|absent| !absent)
            .map_err(|error| error.to_string())
    };
    let presence = exists(&product)
        .and_then(|product| exists(&architecture).map(|architecture| (product, architecture)));
    let (product_exists, architecture_exists) = match presence {
        Ok(presence) => presence,
        Err(error) => return refused(error),
    };
    if !product_exists && !architecture_exists {
        return CheckResult {
            name: "customization".into(),
            status: Status::Pass,
            message: "method product/architecture docs not installed (customization check not applicable)"
                .into(),
            duration: start.elapsed(),
        };
    }

    let mut incomplete = Vec::new();
    for (path, sentinels) in [
        (
            "docs/product.md",
            &[
                "{{PRODUCT_PURPOSE}}",
                "{{PRODUCT_USERS}}",
                "{{PRODUCT_SCOPE}}",
                "{{PRODUCT_NON_GOALS}}",
            ][..],
        ),
        (
            "docs/architecture.md",
            &["{{ARCHITECTURE_OVERVIEW}}", "{{ARCHITECTURE_AREAS}}"][..],
        ),
    ] {
        match crate::bounded_file::read_regular_to_string(&root.join(path)) {
            Ok(content) if sentinels.iter().any(|sentinel| content.contains(sentinel)) => {
                incomplete.push(path.to_string());
            }
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && matches!(crate::absence::proven_absent(&root.join(path)), Ok(true)) =>
            {
                incomplete.push(format!("{path} (missing)"));
            }
            Err(error) => return refused(format!("{path}: {error}")),
        }
    }

    let agents = root.join("AGENTS.md");
    match exists(&agents) {
        Ok(true) => match crate::bounded_file::read_regular_to_string(&agents) {
            Ok(content) if content.contains("<!-- Add project-specific notes here. -->") => {
                incomplete.push("AGENTS.md".to_string());
            }
            Ok(_) => {}
            Err(error) => return refused(format!("AGENTS.md: {error}")),
        },
        Ok(false) => {}
        Err(error) => return refused(error),
    }

    if incomplete.is_empty() {
        CheckResult {
            name: "customization".into(),
            status: Status::Pass,
            message: "consuming-project product, architecture, and agent context are customized"
                .into(),
            duration: start.elapsed(),
        }
    } else {
        CheckResult {
            name: "customization".into(),
            status: Status::Warn(
                remedy::DOCTOR_CUSTOMIZATION.with(&[("path", &incomplete.join(", "))]),
            ),
            message: format!(
                "consuming-project context still needs reconciliation: {}; `/cf-customize` verifies it against README, manifests, code, CI, harness settings, and live tools",
                incomplete.join(", ")
            ),
            duration: start.elapsed(),
        }
    }
}

/// Always-loaded instruction size (TSK-127). Codex concatenates the
/// instruction file of each directory from the project root down to its
/// working directory, reads at most `project_doc_max_bytes` of that chain
/// (32 KiB by default; the project's `.codex/config.toml` may raise it,
/// TSK-267) and silently cuts the rest. The project section sits last in
/// each `AGENTS.md`, so an oversized chain loses the adopter's own rules
/// first. Every directory that holds an instruction file is a possible
/// working directory, so each one's chain is measured. Warns, never fails:
/// the fix is the project's call.
fn check_instructions(opts: &Options) -> CheckResult {
    use crate::scaffold::rule_map::{codex_instruction_limit, LimitSource};

    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let (limit, source) = match codex_instruction_limit(&root) {
        Ok(limit) => limit,
        Err(error) => {
            return CheckResult {
                name: "instructions".into(),
                status: Status::Fail,
                message: format!("cannot read .codex/config.toml: {error}"),
                duration: start.elapsed(),
            }
        }
    };
    let source = match source {
        LimitSource::Default => String::new(),
        LimitSource::ProjectConfig => " (project_doc_max_bytes in .codex/config.toml)".to_string(),
    };
    let mut chains = Vec::new();
    if let Err(error) = instruction_chains(&root, Path::new(""), 0, 0, &mut chains) {
        return CheckResult {
            name: "instruction-budget".into(),
            status: Status::Fail,
            message: format!("cannot read instruction chain: {error}"),
            duration: start.elapsed(),
        };
    }
    let over: Vec<&(String, usize)> = chains.iter().filter(|(_, bytes)| *bytes > limit).collect();
    let (status, message) = if chains.is_empty() {
        (
            Status::Pass,
            "no AGENTS.md (instruction size check not applicable)".to_string(),
        )
    } else if over.is_empty() {
        let (file, bytes) = chains
            .iter()
            .max_by_key(|(_, bytes)| *bytes)
            .expect("chains is not empty");
        (
            Status::Pass,
            format!(
                "{} is {bytes} bytes, {} under Codex's {limit}-byte instruction limit{source}",
                chain_label(file),
                limit - bytes
            ),
        )
    } else {
        let listed: Vec<String> = over
            .iter()
            .map(|(file, bytes)| format!("{} is {bytes} bytes", chain_label(file)))
            .collect();
        (
            Status::Warn(remedy::DOCTOR_INSTRUCTIONS.remedy()),
            format!(
                "{}, over Codex's {limit}-byte instruction limit{source}: Codex cuts the end of the chain, where the project section lives; move project detail into files the section points at",
                listed.join("; ")
            ),
        )
    };
    CheckResult {
        name: "instructions".into(),
        status,
        message,
        duration: start.elapsed(),
    }
}

/// The scaffold version the installed tree carries, for a reading report
/// whose chain differs from the map this binary ships: `scaffold_version`
/// in `project.toml`, else the managed block's marker, else unknown.
fn installed_scaffold_version(root: &Path, agents: Option<&str>) -> String {
    crate::hooks::policy::read_project_toml(root)
        .ok()
        .flatten()
        .and_then(|table| {
            table
                .get("scaffold_version")
                .and_then(toml::Value::as_str)
                .map(ToString::to_string)
        })
        .or_else(|| {
            agents.and_then(|text| {
                let at = text.find("codeflow:managed:begin scaffold=")?;
                let rest = &text[at + "codeflow:managed:begin scaffold=".len()..];
                let end = rest.find(|c: char| c.is_whitespace() || c == '-')?;
                Some(rest[..end].to_string())
            })
        })
        .unwrap_or_else(|| "unknown".to_string())
}

fn reading_kernel(root: &Path) -> std::io::Result<Option<String>> {
    crate::reading::regular_text(&root.join("AGENTS.md"))
}

fn reading_skills(root: &Path) -> Result<(crate::reading::SkillFiles, &'static str), String> {
    let mut files = crate::reading::SkillFiles::new();
    for tree in [".claude/skills", ".agents/skills"] {
        crate::reading::load_skill_tree(&root.join(tree), &mut files)
            .map_err(|error| format!("cannot read skill tree {tree}: {error}"))?;
        if !files.is_empty() {
            return Ok((files, tree));
        }
    }
    Ok((files, ".claude/skills"))
}

/// One reading measure with the path its note or warning names.
type Measured = (crate::reading::Measure, String);

/// What one reading run measured.
#[derive(Debug, Default)]
struct ReadingSizes {
    /// Advisory measures: a note above the guideline, never a warning.
    advisory: Vec<Measured>,
    /// Description measures against the API limit: a warning above it.
    descriptions: Vec<Measured>,
    /// Lines reported as information, such as a chain whose installed read
    /// edges differ from the shipped map.
    information: Vec<String>,
}

/// Measure the kernel, the always-loaded set `always`, the per-task chain
/// and each shipped skill and agent under `root` against `guidelines`.
/// A shipped agent file that is missing or not a regular file is skipped;
/// one that exists but cannot be read is the error, naming its path.
fn reading_sizes(
    root: &Path,
    agents: Option<&str>,
    always: Option<crate::reading::AlwaysLoaded>,
    files: &crate::reading::SkillFiles,
    skill_tree: &str,
    guidelines: &crate::reading::Guidelines,
) -> std::io::Result<ReadingSizes> {
    use crate::hooks::guidance::{installed_inventory, SCAFFOLD_MANIFEST};
    use crate::reading::{self, Inventory, Measure, Unit};
    use crate::scaffold::rule_map;
    use crate::scaffold::Tier;

    let mut sizes = ReadingSizes::default();
    if let Some(block) = agents.and_then(rule_map::managed_block) {
        sizes.advisory.push((
            Measure {
                subject: "kernel (AGENTS.md managed block)".to_string(),
                value: reading::authored_len(block.as_bytes()),
                guideline: guidelines.kernel_bytes,
                unit: Unit::Bytes,
                basis: reading::KERNEL_BASIS,
            },
            "the managed block of AGENTS.md".to_string(),
        ));
    }
    if let Some(set) = always {
        let file = set.file.clone();
        sizes
            .advisory
            .push((set.measure(guidelines.instructions_lines), file));
    }

    let mut shipped_skills = BTreeSet::new();
    let mut shipped_agents = BTreeSet::new();
    for tier in [Tier::Minimal, Tier::Standard, Tier::Full] {
        let inventory = installed_inventory(SCAFFOLD_MANIFEST, tier);
        shipped_skills.extend(inventory.skills);
        shipped_agents.extend(inventory.agents);
    }
    if !files.is_empty() {
        let chain = reading::reading_chain(files, &Inventory::SHIPPED);
        if !chain.files.is_empty() {
            if chain.errors.is_empty() {
                sizes.advisory.push((
                    chain.measure(guidelines),
                    "the files of the per-task reading chain".to_string(),
                ));
            } else {
                sizes.information.push(format!(
                    "per-task reading chain {} bytes (information only: {} installed read edges differ from the map codeflow {} ships, and the installed skills are scaffold {}; `codeflow update` aligns them)",
                    chain.total,
                    chain.errors.len(),
                    env!("CARGO_PKG_VERSION"),
                    installed_scaffold_version(root, agents)
                ));
            }
        }
        for measure in reading::skill_measures(files, guidelines) {
            if shipped_skills.contains(&measure.subject) {
                let path = format!("{skill_tree}/{}/", measure.subject);
                sizes.advisory.push((measure, path));
            }
        }
        for measure in reading::description_measures(files) {
            let name = measure
                .subject
                .strip_suffix(" description")
                .unwrap_or(&measure.subject)
                .to_string();
            if shipped_skills.contains(&name) {
                sizes
                    .descriptions
                    .push((measure, format!("{skill_tree}/{name}/SKILL.md")));
            }
        }
    }
    for name in &shipped_agents {
        let path = format!(".claude/agents/{name}.md");
        let Some(text) = reading::regular_text(&root.join(&path))? else {
            continue;
        };
        sizes.advisory.push((
            reading::body_measure(name, &text, guidelines.body_lines),
            path.clone(),
        ));
        if let Some(measure) = reading::description_measure(name, &text) {
            sizes.descriptions.push((measure, path));
        }
    }
    Ok(sizes)
}

/// The measures joined for a report.
fn listed_measures(items: &[&Measured]) -> String {
    items
        .iter()
        .map(|(measure, _)| measure.to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The measures above their guidelines, each with its basis.
fn listed_with_basis(items: &[&Measured]) -> String {
    items
        .iter()
        .map(|(measure, _)| measure.with_basis())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The reading verdict: a description over the API limit or an unreadable
/// `[reading]` section warns, an advisory measure above its guideline
/// notes, and within every number the check passes and states them.
/// `own` names the `[reading]` keys the project set.
fn reading_verdict(
    sizes: &ReadingSizes,
    own: &[&str],
    config_error: Option<&str>,
) -> (Status, String) {
    use std::fmt::Write as _;

    use crate::reading;

    let (over, within): (Vec<&Measured>, Vec<&Measured>) = sizes
        .advisory
        .iter()
        .partition(|(measure, _)| measure.over());
    let long: Vec<&Measured> = sizes
        .descriptions
        .iter()
        .filter(|(measure, _)| measure.over())
        .collect();
    let mut tail = String::new();
    if let Some(longest) = sizes
        .descriptions
        .iter()
        .map(|(measure, _)| measure.value)
        .max()
    {
        let _ = write!(
            tail,
            "; descriptions at most {longest} of {} characters",
            reading::DESCRIPTION_LIMIT_CHARS
        );
    }
    if !own.is_empty() {
        let _ = write!(
            tail,
            " (project values for {} in the [reading] section of project.toml)",
            own.join(", ")
        );
    }
    for item in &sizes.information {
        let _ = write!(tail, "; {item}");
    }

    if sizes.advisory.is_empty() && sizes.descriptions.is_empty() {
        return (
            Status::Pass,
            "no AGENTS.md managed block or installed skills (reading sizes not applicable)"
                .to_string(),
        );
    }
    if let Some(error) = config_error {
        return (
            Status::Warn(remedy::DOCTOR_READING_CONFIG.remedy()),
            format!(
                "the [reading] section of project.toml was not read ({error}), so the shipped guidelines apply: {}{tail}",
                listed_measures(&sizes.advisory.iter().collect::<Vec<_>>())
            ),
        );
    }
    if !long.is_empty() {
        let named: Vec<String> = long
            .iter()
            .map(|(measure, path)| {
                format!(
                    "{} ({path}) is {} characters, over the {}-character API limit (Claude Code cuts the listing at {})",
                    measure.subject,
                    measure.value,
                    measure.guideline,
                    reading::DESCRIPTION_LISTING_CHARS
                )
            })
            .collect();
        let paths: Vec<&str> = long.iter().map(|(_, path)| path.as_str()).collect();
        let above = if over.is_empty() {
            String::new()
        } else {
            format!("; above guideline: {}", listed_with_basis(&over))
        };
        return (
            Status::Warn(remedy::DOCTOR_DESCRIPTION.with(&[("path", &paths.join(", "))])),
            format!(
                "{}{above}. Within: {}{tail}",
                named.join("; "),
                listed_measures(&within)
            ),
        );
    }
    if over.is_empty() {
        return (
            Status::Pass,
            format!("within guidelines: {}{tail}", listed_measures(&within)),
        );
    }
    let subjects = over
        .iter()
        .map(|(_, path)| path.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    (
        Status::Note(remedy::DOCTOR_READING.with(&[("path", &subjects)])),
        format!(
            "above guideline: {}. Guidelines are notes, never failures: move detail behind a trigger (an index entry or a conditional read) to clear this, never cut a duty. Within: {}{tail}",
            listed_with_basis(&over),
            listed_measures(&within)
        ),
    )
}

/// Reading sizes (TSK-150, TSK-267): the always-read kernel (the managed
/// block of `AGENTS.md`), the always-loaded instruction set, the per-task
/// reading chain of the installed shipped skills, and each shipped skill
/// and agent body, each against an advisory guideline from
/// [`crate::reading`] or the project's `[reading]` section. Within every
/// guideline is a pass that states the numbers; above one is a note that
/// states the measure with its basis and names moving detail behind a
/// trigger as the step that clears it, never a warning. Two real limits
/// warn: a skill or agent description over the API limit here, and the
/// Codex limit on the whole `AGENTS.md` in the `instructions` check. An
/// `AGENTS.md` or skill tree that cannot be read fails (TSK-238).
fn check_reading(opts: &Options) -> CheckResult {
    use crate::reading::Guidelines;
    use crate::scaffold::rule_map;
    use crate::scaffold::state::ReadingConfig;

    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let agents = match reading_kernel(&root) {
        Ok(agents) => agents,
        Err(error) => {
            return CheckResult {
                name: "reading".into(),
                status: Status::Fail,
                message: format!("cannot read AGENTS.md: {error}"),
                duration: start.elapsed(),
            }
        }
    };
    let (files, skill_tree) = match reading_skills(&root) {
        Ok(skills) => skills,
        Err(error) => {
            return CheckResult {
                name: "reading".into(),
                status: Status::Fail,
                message: error,
                duration: start.elapsed(),
            }
        }
    };
    let unreadable = |what: &str, error: &dyn std::fmt::Display| CheckResult {
        name: "reading".into(),
        status: Status::Fail,
        message: format!("cannot read {what}: {error}"),
        duration: start.elapsed(),
    };
    let limit = match rule_map::codex_instruction_limit(&root) {
        Ok((limit, _)) => limit,
        Err(error) => return unreadable(".codex/config.toml", &error),
    };
    let always = match crate::reading::always_loaded(&root) {
        Ok(always) => always,
        Err(error) => return unreadable("the always-loaded instructions", &error),
    };
    let defaults = Guidelines {
        kernel_bytes: rule_map::managed_block_guideline(limit),
        ..Guidelines::default()
    };
    let (guidelines, own, config_error) = match ReadingConfig::load(&root) {
        Ok(config) => (config.guidelines(defaults), config.set_keys(), None),
        Err(error) => (defaults, Vec::new(), Some(error.to_string())),
    };
    let sizes = match reading_sizes(
        &root,
        agents.as_deref(),
        always,
        &files,
        skill_tree,
        &guidelines,
    ) {
        Ok(sizes) => sizes,
        Err(error) => return unreadable("a shipped agent", &error),
    };
    let (status, message) = reading_verdict(&sizes, &own, config_error.as_deref());
    CheckResult {
        name: "reading".into(),
        status,
        message,
        duration: start.elapsed(),
    }
}

/// Directory depth past which the instruction walk stops.
const INSTRUCTION_WALK_DEPTH: usize = 16;

/// Collect `(instruction file, chain bytes)` for every directory under
/// `root` that holds a non-empty instruction file, where the chain is that
/// file plus the files of its ancestors up to `root`, as Codex loads them.
/// Hidden directories, build output and nested repositories or worktrees
/// (a directory holding `.git`) are not part of this project's chain;
/// symlinked directories are not followed.
fn instruction_chains(
    root: &Path,
    relative: &Path,
    depth: usize,
    inherited: usize,
    chains: &mut Vec<(String, usize)>,
) -> std::io::Result<()> {
    let dir = root.join(relative);
    let mut total = inherited;
    if let Some((name, bytes)) = crate::scaffold::rule_map::instruction_file(&dir)? {
        total += bytes;
        chains.push((crate::portable_path::slashed(&relative.join(name)), total));
    }
    if depth >= INSTRUCTION_WALK_DEPTH {
        return Err(std::io::Error::other(
            "instruction walk depth limit reached",
        ));
    }
    let mut children = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name();
            let bytes = name.as_encoded_bytes();
            if !bytes.starts_with(b".") && !matches!(bytes, b"target" | b"node_modules") {
                children.push(name);
            }
        }
    }
    children.sort();
    for child in children {
        let relative = relative.join(child);
        if root.join(&relative).join(".git").try_exists()? {
            continue;
        }
        instruction_chains(root, &relative, depth + 1, total, chains)?;
    }
    Ok(())
}

fn chain_label(file: &str) -> String {
    // The file is a storage key; a person sees its display form.
    let shown = crate::git::display_key(file);
    if Path::new(file)
        .parent()
        .is_some_and(|parent| parent.as_os_str().is_empty())
    {
        shown
    } else {
        format!("{shown} with its parent instructions")
    }
}

/// Generic-testing config health. When `.codeflow/test-config.json` exists,
/// runs the testing engine's config-health checks (cwd existence, command
/// parsing, path safety, glob validity, runner probes, …) and WARNS with a
/// compact summary if any fail. Skips cleanly (Pass) when the file is absent —
/// a project need not configure the testing engine. WARN only, never a block:
/// the authoritative gate is `codeflow test` itself.
fn check_test_config(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let root = PathBuf::from(&opts.project_dir);
    let config_path = root.join(".codeflow").join("test-config.json");

    let absent = match input_absent(&config_path) {
        Ok(absent) => absent,
        Err(error) => return input_failure("test-config", start, &config_path, error),
    };
    if absent {
        return CheckResult {
            name: "test-config".into(),
            status: Status::Pass,
            message: "no .codeflow/test-config.json (generic testing engine not configured)".into(),
            duration: start.elapsed(),
        };
    }

    if let Err(error) = crate::testing::config::load_test_config(&config_path) {
        return input_failure("test-config", start, &config_path, error);
    }
    let checks = crate::testing::doctor::run_all_checks(&root);
    let failures: Vec<String> = checks
        .iter()
        .filter(|c| c.status == crate::testing::doctor::CheckStatus::Fail)
        .map(|c| c.name.clone())
        .collect();
    let warnings: Vec<String> = checks
        .iter()
        .filter(|c| c.status == crate::testing::doctor::CheckStatus::Warn)
        .map(|c| c.name.clone())
        .collect();

    if failures.is_empty() && warnings.is_empty() {
        return CheckResult {
            name: "test-config".into(),
            status: Status::Pass,
            message: format!("test-config.json healthy ({} checks passed)", checks.len()),
            duration: start.elapsed(),
        };
    }

    // A missing coverage producer is named with its install command in the
    // summary itself, so the one doctor line says what to install (TSK-1014).
    let producers: String = checks
        .iter()
        .filter(|c| {
            c.status == crate::testing::doctor::CheckStatus::Warn
                && c.name.ends_with(".coverage-producer")
        })
        .flat_map(|c| ["; ", c.message.as_str()])
        .collect();

    if failures.is_empty() {
        return CheckResult {
            name: "test-config".into(),
            status: Status::Warn(remedy::DOCTOR_TEST_CONFIG.remedy()),
            message: format!(
                "{} test-config warning(s): {}{producers} — run `codeflow doctor --check test-config` for the aggregate result and inspect the config",
                warnings.len(),
                warnings.join(", ")
            ),
            duration: start.elapsed(),
        };
    }

    CheckResult {
        name: "test-config".into(),
        status: Status::Warn(remedy::DOCTOR_TEST_CONFIG.remedy()),
        message: format!(
            "{} test-config health check(s) failed: {}{producers} — run `codeflow doctor --check test-config` for detail",
            failures.len(),
            failures.join(", ")
        ),
        duration: start.elapsed(),
    }
}

fn check_policy_source(opts: &Options) -> CheckResult {
    let start = Instant::now();
    let (status, message) =
        match crate::hooks::landed_policy::diagnostic(Path::new(&opts.project_dir)) {
            Ok(message) => (
                Status::Pass,
                match crate::hooks::landed_policy::baseline_note(Path::new(&opts.project_dir)) {
                    Some(note) => format!("{message}; {note}"),
                    None => message,
                },
            ),
            Err(message) => (Status::Fail, message),
        };
    CheckResult {
        name: "policy-source".into(),
        status,
        message,
        duration: start.elapsed(),
    }
}

/// The commit-time secret scan's engine (TSK-412): with
/// `git.secret_scan_engine: gitleaks`, the folders searched, the binary
/// found with its checksum and version, and the pin expected. It runs the
/// binary, to read its version, only when its checksum is the pinned one.
/// Unusable is a failure at `block` and a warning at `warn`, as the hook
/// judges it.
fn check_secret_engine(opts: &Options) -> CheckResult {
    use crate::hooks::gitleaks::Engine;
    use crate::hooks::policy::{Policy, SecretScanEngine};
    let start = Instant::now();
    let result = |status, message| CheckResult {
        name: "secret-engine".into(),
        status,
        message,
        duration: start.elapsed(),
    };
    let policy = match Policy::load_effective(Path::new(&opts.project_dir)) {
        Ok((policy, _)) => policy.git,
        Err(error) => return result(Status::Fail, format!("cannot read policy: {error}")),
    };
    if policy.secret_scan_engine == SecretScanEngine::Builtin {
        return result(
            Status::Pass,
            "the staged secret scan runs the built-in patterns only (git.secret_scan_engine is builtin)".into(),
        );
    }
    if !policy.secret_scan.is_active() {
        return result(
            Status::Pass,
            format!(
                "git.secret_scan is {}, so the staged scan and its gitleaks engine do not run",
                policy.secret_scan
            ),
        );
    }
    let engine = Engine::with_path(opts.env("PATH").as_deref());
    let searched = if engine.search.is_empty() {
        "searched no folder (PATH has no absolute entry)".to_string()
    } else {
        format!(
            "searched {}",
            engine
                .search
                .iter()
                .map(|dir| crate::git::display_path(dir))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let pin = engine.expected.describe();
    match engine.verify() {
        Ok(verified) => result(
            Status::Pass,
            format!(
                "gitleaks {} at {} with sha256 {}; the pin is {pin}; {searched}",
                engine.expected.version,
                crate::git::display_path(&verified.path),
                verified.sha256
            ),
        ),
        Err(unusable) => {
            let message = format!("{}; the pin is {pin}; {searched}", unusable.describe());
            if policy.secret_scan == crate::hooks::PolicyLevel::Block {
                result(Status::Fail, message)
            } else {
                let archive = engine
                    .expected
                    .archive
                    .clone()
                    .unwrap_or_else(|| "none is pinned for this platform".to_string());
                result(
                    Status::Warn(
                        crate::remedy::SECRET_ENGINE_UNAVAILABLE.with(&[("archive", &archive)]),
                    ),
                    message,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The step a warning names, or "" for any other status.
    fn warn_remedy(result: &CheckResult) -> &str {
        match &result.status {
            Status::Warn(remedy) => remedy,
            _ => "",
        }
    }

    use super::*;

    fn test_opts() -> Options {
        Options {
            look_path: Some(|_| Err("not found".into())),
            exec_command: Some(|_, _| Err("not available".into())),
            // Never the real user's harness state.
            harness_home: Some(PathBuf::from("/nonexistent/codeflow-test-home")),
            env_var: Some(|_| None),
            ..Options::default()
        }
    }

    #[test]
    fn id_registry_refuses_when_project_state_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        // A project.toml without the state fields `init` writes.
        std::fs::write(cf.join("project.toml"), "tier = \"standard\"\n").unwrap();
        let opts = Options {
            project_dir: dir.path().to_string_lossy().into_owned(),
            ..test_opts()
        };
        let result = check_id_registry(&opts);
        assert!(matches!(result.status, Status::Fail), "{}", result.message);
        assert!(
            result
                .message
                .starts_with("durable-work tracking cannot be determined:"),
            "{}",
            result.message
        );
        assert!(result
            .message
            .contains("clear it: repair .codeflow/project.toml"));
    }

    #[test]
    fn id_registry_passes_when_tracking_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let opts = Options {
            project_dir: dir.path().to_string_lossy().into_owned(),
            ..test_opts()
        };
        let result = check_id_registry(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
    }

    #[test]
    fn test_check_names_count() {
        assert_eq!(check_names().len(), 27);
    }

    #[test]
    fn test_check_registry_has_all_entries() {
        let registry = check_registry();
        for &name in CHECK_NAMES {
            assert!(registry.contains_key(name), "missing check: {name}");
        }
    }

    fn write_binding(directory: &Path, observed_effort: &str) {
        std::fs::create_dir_all(directory).unwrap();
        let digest = format!("sha256:{}", "a".repeat(64));
        let record = serde_json::json!({
            "schema_version": 1,
            "binding_id": "orchid-approved-high",
            "provider": "anthropic",
            "lineage": "claude",
            "eligible_roles": ["primary", "reviewer", "claude-judgment-primary"],
            "qualified_at": "2026-07-25T10:00:00Z",
            "requested": {
                "model": "orchid-one-pin",
                "effort": "high",
                "harness": "claude-code",
                "harness_version": "2.1.220",
                "settings_digest": digest
            },
            "observed": {
                "model": "orchid-one-pin",
                "effort": observed_effort,
                "evidence": [{"kind": "session", "digest": digest}]
            },
            "qualification": {
                "run_id": "full-1",
                "suite": "full",
                "suite_digest": digest,
                "result_digest": digest,
                "codeflow_revision": "abc123"
            },
            "settings_sources": [],
            "approval": {
                "reviewer": "operator",
                "reviewed_at": "2026-07-25T10:00:00Z"
            }
        });
        std::fs::write(
            directory.join("orchid-approved-high.json"),
            serde_json::to_vec_pretty(&record).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn model_bindings_without_records_reports_the_managed_catalog_without_probing() {
        let directory = tempfile::tempdir().unwrap();
        let opts = Options {
            qualification_dir: Some(directory.path().join("qualified-bindings")),
            look_path: Some(|_| panic!("no binding record, so nothing to probe")),
            exec_command: Some(|_, _| panic!("doctor must not launch a model")),
            ..Options::default()
        };
        let result = check_model_bindings(&opts);
        // The managed roster is designated, not qualified: advisory, never a failure.
        assert!(result.status.is_warn(), "got: {}", result.message);
        for expected in [
            "illustrative: context-free, not a task's resolution",
            "designated version with no full-suite record",
            "no promoted model bindings and no project selection",
            "doctor did not launch a model",
        ] {
            assert!(result.message.contains(expected), "missing {expected}");
        }
    }

    #[test]
    fn model_bindings_pass_observable_version_drift_check() {
        let directory = tempfile::tempdir().unwrap();
        write_binding(directory.path(), "high");
        let mut opts = test_opts();
        opts.qualification_dir = Some(directory.path().to_path_buf());
        opts.look_path = Some(|name| {
            (name == "claude")
                .then(|| "/usr/local/bin/claude".into())
                .ok_or_else(|| "not found".into())
        });
        opts.exec_command = Some(|_, args| {
            assert_eq!(args, ["--version"]);
            Ok("2.1.220 (Claude Code)\n".into())
        });
        let result = check_model_bindings(&opts);
        assert!(result.status.is_warn(), "got: {}", result.message);
        assert!(result
            .message
            .contains("1 approved binding(s) passed structural, harness-version"));
        assert!(!result.message.contains("requalification"));
    }

    #[test]
    fn a_binding_whose_harness_has_no_version_probe_is_a_note() {
        // TSK-147: doctor cannot observe the codex-app version, so this is a
        // note naming the manual confirmation, never a warning that stays.
        let directory = tempfile::tempdir().unwrap();
        write_binding(directory.path(), "high");
        let path = directory.path().join("orchid-approved-high.json");
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        record["binding_id"] = "codex-app-sol-high".into();
        record["provider"] = "openai".into();
        record["lineage"] = "codex".into();
        record["requested"]["model"] = "gpt-6-sol".into();
        record["requested"]["harness"] = "codex-app".into();
        record["requested"]["harness_version"] = "1.0.0".into();
        record["observed"]["model"] = "gpt-6-sol".into();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(
            directory.path().join("codex-app-sol-high.json"),
            serde_json::to_vec_pretty(&record).unwrap(),
        )
        .unwrap();
        let mut opts = test_opts();
        opts.qualification_dir = Some(directory.path().to_path_buf());
        let result = check_model_bindings(&opts);
        // The unobservable binding alone is a note (DOCTOR_CANARY). The
        // managed schema 5 catalog adds its standing warning until each
        // designated version has a full-suite record (ADR-0069), and a
        // warning outranks a note, so the check warns and still names the
        // binding doctor cannot probe.
        assert!(
            result.status.is_warn(),
            "{:?}: {}",
            result.status,
            result.message
        );
        assert!(
            result.message.contains("no external probe"),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .contains("designated version with no full-suite record"),
            "{}",
            result.message
        );
    }

    fn write_project_selection(root: &Path, binding_id: &str) {
        let directory = root.join(".codeflow");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("model-selection.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": 1,
                "bindings": [{
                    "role": "claude-judgment-primary",
                    "binding_id": binding_id
                }]
            }))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn model_bindings_reports_a_valid_active_project_selection() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("qualified-bindings");
        write_binding(&directory, "high");
        write_project_selection(workspace.path(), "orchid-approved-high");
        let mut opts = test_opts();
        opts.project_dir = workspace.path().to_string_lossy().into_owned();
        opts.qualification_dir = Some(directory);
        opts.look_path = Some(|name| {
            (name == "claude")
                .then(|| "/usr/local/bin/claude".into())
                .ok_or_else(|| "not found".into())
        });
        opts.exec_command = Some(|_, _| Ok("2.1.220 (Claude Code)".into()));
        let result = check_model_bindings(&opts);
        assert!(result.status.is_warn(), "got: {}", result.message);
        assert!(result
            .message
            .contains("project selection: claude-judgment-primary=orchid-approved-high"));
    }

    #[test]
    fn model_bindings_missing_active_record_fails_closed() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("qualified-bindings");
        std::fs::create_dir_all(&directory).unwrap();
        write_project_selection(workspace.path(), "missing");
        let mut opts = test_opts();
        opts.project_dir = workspace.path().to_string_lossy().into_owned();
        opts.qualification_dir = Some(directory);
        let result = check_model_bindings(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("missing binding record"));
    }

    #[test]
    fn model_bindings_active_drift_is_a_failure_not_a_warning() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("qualified-bindings");
        write_binding(&directory, "high");
        write_project_selection(workspace.path(), "orchid-approved-high");
        let mut opts = test_opts();
        opts.project_dir = workspace.path().to_string_lossy().into_owned();
        opts.qualification_dir = Some(directory);
        opts.look_path = Some(|name| {
            (name == "claude")
                .then(|| "/usr/local/bin/claude".into())
                .ok_or_else(|| "not found".into())
        });
        opts.exec_command = Some(|_, _| Ok("2.2.0 (Claude Code)".into()));
        let result = check_model_bindings(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("No override is applied"));
    }

    #[test]
    fn model_bindings_requested_observed_mismatch_fails() {
        let directory = tempfile::tempdir().unwrap();
        write_binding(directory.path(), "xhigh");
        let mut opts = test_opts();
        opts.qualification_dir = Some(directory.path().to_path_buf());
        let result = check_model_bindings(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("requested and observed"));
    }

    #[test]
    fn model_bindings_reports_harness_and_settings_drift_without_guessing_model() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("qualified-bindings");
        let settings = workspace.path().join("settings.json");
        std::fs::write(&settings, b"initial").unwrap();
        write_binding(&directory, "high");
        let record_path = directory.join("orchid-approved-high.json");
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
        record["settings_sources"] = serde_json::json!([{
            "path": settings.to_string_lossy(),
            "digest": format!("sha256:{}", sha256_hex(b"initial"))
        }]);
        std::fs::write(&record_path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
        std::fs::write(&settings, b"changed").unwrap();

        let mut opts = test_opts();
        opts.qualification_dir = Some(directory);
        opts.look_path = Some(|name| {
            (name == "claude")
                .then(|| "/usr/local/bin/claude".into())
                .ok_or_else(|| "not found".into())
        });
        opts.exec_command = Some(|_, _| Ok("2.2.0 (Claude Code)".into()));
        let result = check_model_bindings(&opts);
        assert!(result.status.is_warn());
        assert!(result.message.contains("harness version changed"));
        assert!(result.message.contains("settings changed"));
        assert!(result.message.contains("never inferred by doctor"));
    }

    #[test]
    fn model_bindings_bounds_settings_source_reads() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("qualified-bindings");
        let settings = workspace.path().join("settings.json");
        let file = std::fs::File::create(&settings).unwrap();
        file.set_len(MAX_SETTINGS_BYTES + 1).unwrap();
        write_binding(&directory, "high");
        let record_path = directory.join("orchid-approved-high.json");
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
        record["settings_sources"] = serde_json::json!([{
            "path": settings.to_string_lossy(),
            "digest": format!("sha256:{}", sha256_hex(b"unused"))
        }]);
        std::fs::write(&record_path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();

        let mut opts = test_opts();
        opts.qualification_dir = Some(directory);
        opts.look_path = Some(|name| {
            (name == "claude")
                .then(|| "/usr/local/bin/claude".into())
                .ok_or_else(|| "not found".into())
        });
        opts.exec_command = Some(|_, _| Ok("2.1.220 (Claude Code)".into()));
        let result = check_model_bindings(&opts);
        assert!(result.status.is_warn());
        assert!(result.message.contains("exceeds 16777216 byte limit"));
    }

    #[test]
    fn probe_versions_use_the_allowlisted_banner_position() {
        assert_eq!(
            probe_version("claude-cli-version", "2.1.220 (Claude Code)"),
            Some("2.1.220")
        );
        assert_eq!(
            probe_version("codex-cli-version", "codex-cli 0.144.3"),
            Some("0.144.3")
        );
        assert_eq!(
            probe_version("grok-cli-version", "grok 1.0.13 (5e9a58528b76) [stable]"),
            Some("1.0.13")
        );
        assert_ne!(
            probe_version("claude-cli-version", "3.0.0 (compat 2.1.220)"),
            Some("2.1.220")
        );
        assert_eq!(probe_version("unknown", "1.0.0"), None);
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_timeout_terminates_the_process_tree() {
        let started = Instant::now();
        let error =
            run_bounded_command("sh", &["-c", "sleep 2"], Duration::from_millis(50)).unwrap_err();
        assert!(error.contains("timed out after 50 ms"));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_timeout_bounds_inherited_output_pipes() {
        let started = Instant::now();
        let error = run_bounded_command(
            "sh",
            &["-c", "sleep 2 & printf 'ready\\n'"],
            Duration::from_millis(50),
        )
        .unwrap_err();
        assert!(error.contains("timed out after 50 ms"));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// TSK-1347: an answer doctor judges is whole or an error. A long
    /// answer keeps its front, and one over the limit never comes back as
    /// its tail, which could parse as a workflow with no `on:`.
    #[cfg(unix)]
    #[test]
    fn a_judged_answer_is_whole_or_refused() {
        let print = |bytes: usize| format!("printf start; head -c {bytes} /dev/zero | tr '\\0' x");
        let timeout = Duration::from_secs(30);
        let past_a_probe = VERSION_PROBE_OUTPUT_BYTES * 2;
        let answer = run_complete_command(
            "sh",
            &["-c", &print(past_a_probe)],
            timeout,
            HOST_ANSWER_BYTES,
        )
        .unwrap();
        assert!(answer.starts_with("start"), "{}", &answer[..16]);
        assert_eq!(answer.len(), past_a_probe + "start".len());

        let error = run_complete_command("sh", &["-c", &print(4096)], timeout, 2048).unwrap_err();
        assert!(error.contains("more than 2 KiB"), "{error}");
        // Callers read "404" in an error as a missing resource, and this
        // error names the limit in KiB.
        assert!(!(HOST_ANSWER_BYTES / 1024).to_string().contains("404"));

        let error = run_complete_command("sh", &["-c", "echo refused >&2; exit 1"], timeout, 2048)
            .unwrap_err();
        assert!(error.contains("refused"), "{error}");
    }

    #[test]
    fn test_run_check_unknown() {
        let opts = test_opts();
        let result = run_check("nonexistent", &opts);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("not found"));
    }

    #[test]
    fn test_check_claude_not_found_warns() {
        let opts = test_opts();
        let result = check_claude(&opts);
        assert!(result.status.is_warn());
    }

    #[test]
    fn test_check_claude_found() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| {
            if name == "claude" {
                Ok("/usr/local/bin/claude".into())
            } else {
                Err("not found".into())
            }
        });
        let result = check_claude(&opts);
        assert_eq!(result.status, Status::Pass);
    }

    #[test]
    fn test_check_codex_not_scaffolded_passes_quietly() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_codex(&opts);
        assert_eq!(r.status, Status::Pass);
        assert!(
            r.message.contains("no .codex/hooks.json"),
            "got: {}",
            r.message
        );
    }

    /// The shipped `.codex/hooks.json`, and the `trusted_hash` values Codex
    /// 0.157.1 recorded in `~/.codex/config.toml` for it after `/hooks`
    /// approval (observed 2026-09-28; the hash does not depend on the path).
    const SHIPPED_CODEX_HOOKS: &str = include_str!("../../../../assets/base/codex/hooks.json");
    /// The shipped file as Codex 0.157.1 trusted it, before TSK-128 added
    /// the prompt hook.
    const OBSERVED_CODEX_HOOKS: &str = r#"{"hooks": {
      "PreToolUse": [{"matcher": "^(Bash|PowerShell)$", "hooks": [
        {"type": "command", "command": "codeflow hook git-guard", "timeout": 10},
        {"type": "command", "command": "codeflow hook exec-guard", "timeout": 10}]}],
      "SessionStart": [{"matcher": "startup|resume|clear|compact", "hooks": [
        {"type": "command", "command": "codeflow hook session-orient", "timeout": 10}]}]}}"#;
    const CODEX_TRUSTED: [(&str, &str); 3] = [
        (
            "pre_tool_use:0:0",
            "sha256:42d1067865f6352ae0975d92a473334f58d7748b8afb7a27e36b7dc834d204d3",
        ),
        (
            "pre_tool_use:0:1",
            "sha256:02d37e4136d171ce43056b705e61eade1ae3c7d97bfd1f497197413be24a42ce",
        ),
        (
            "session_start:0:0",
            "sha256:261fbd3855b8f99f89ac885329096492c3635babbedd779a4526fc46a586bf66",
        ),
    ];

    /// `path`'s canonical form, as a harness records it in a trust key (the
    /// plain drive form on Windows), escaped for a TOML basic string.
    fn toml_path(path: &Path) -> String {
        crate::portable_path::canonicalize(path)
            .unwrap()
            .display()
            .to_string()
            .replace('\\', "\\\\")
    }

    /// A project with `hooks` as its `.codex/hooks.json`, and a harness home
    /// whose Codex config trusts `trusted` handler keys at their hashes.
    fn codex_project(hooks: &str, trusted: &[(&str, &str)]) -> (tempfile::TempDir, Options) {
        use std::fmt::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".codex")).unwrap();
        std::fs::write(project.join(".codex/hooks.json"), hooks).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let hooks_path = toml_path(&project.join(".codex/hooks.json"));
        let mut config = String::new();
        for (key, hash) in trusted {
            let _ = writeln!(
                config,
                "[hooks.state.\"{hooks_path}:{key}\"]\ntrusted_hash = \"{hash}\"\n"
            );
        }
        std::fs::write(home.join(".codex/config.toml"), config).unwrap();
        let mut opts = test_opts();
        opts.project_dir = project.to_string_lossy().into_owned();
        opts.harness_home = Some(home);
        (dir, opts)
    }

    #[test]
    fn codex_trust_recorded_for_every_hook_is_configured_not_run() {
        // TSK-147: doctor reads the trust Codex records instead of warning
        // that it cannot; the hashes are Codex's own.
        let (_dir, opts) = codex_project(OBSERVED_CODEX_HOOKS, &CODEX_TRUSTED);
        let r = check_codex(&opts);
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
        assert!(r.message.contains("3 of 3"), "{}", r.message);
    }

    #[test]
    fn the_shipped_codex_hooks_are_all_hashable() {
        // Contract 3 changes every command, including the fifth edit guard;
        // none matches the three older approvals in this observed fixture.
        let (_dir, opts) = codex_project(SHIPPED_CODEX_HOOKS, &CODEX_TRUSTED);
        let r = check_codex(&opts);
        assert!(r.status.is_warn(), "{}", r.message);
        assert!(r.message.contains("0 of 5"), "{}", r.message);
    }

    #[test]
    fn codex_hooks_without_recorded_trust_warn_with_the_approval_step() {
        let (_dir, opts) = codex_project(OBSERVED_CODEX_HOOKS, &CODEX_TRUSTED[..1]);
        let r = check_codex(&opts);
        assert!(r.status.is_warn(), "{}", r.message);
        assert!(r.message.contains("1 of 3"), "{}", r.message);
        assert!(
            warn_remedy(&r).contains("`/hooks` inside interactive codex")
                && warn_remedy(&r).contains("codeflow doctor --check codex"),
            "{}",
            warn_remedy(&r)
        );
        // No Codex config at all: nothing trusted.
        let (dir, mut opts) = codex_project(SHIPPED_CODEX_HOOKS, &[]);
        opts.harness_home = Some(dir.path().join("elsewhere"));
        assert!(check_codex(&opts).status.is_warn());
    }

    #[test]
    fn a_codex_hook_changed_since_approval_warns() {
        let changed = OBSERVED_CODEX_HOOKS.replacen("\"timeout\": 10", "\"timeout\": 20", 1);
        let (_dir, opts) = codex_project(&changed, &CODEX_TRUSTED);
        let r = check_codex(&opts);
        assert!(r.status.is_warn(), "{}", r.message);
        assert!(r.message.contains("2 of 3"), "{}", r.message);
    }

    #[test]
    fn a_codex_hook_shape_doctor_cannot_hash_is_a_note() {
        let odd = r#"{"hooks": {"Stop": [{"matcher": "", "hooks": [{"type": "command", "command": "x", "timeout": 5, "statusMessage": "s"}]}]}}"#;
        let (_dir, opts) = codex_project(odd, &[]);
        let r = check_codex(&opts);
        let Status::Note(remedy) = &r.status else {
            panic!("expected a note: {:?}", r.status);
        };
        assert!(remedy.contains("cannot verify"), "{remedy}");
        assert!(remedy.contains("`/hooks`"), "{remedy}");
    }

    /// `CODEX_TRUSTED` with each record's body replaced by `entry`, where
    /// `{hash}` is the record's own hash.
    fn codex_config_with(entry: &str) -> String {
        use std::fmt::Write as _;
        let mut config = String::new();
        for (key, hash) in CODEX_TRUSTED {
            let _ = writeln!(
                config,
                "[hooks.state.\"<path>:{key}\"]\n{}\n",
                entry.replace("{hash}", hash)
            );
        }
        config
    }

    fn rewrite_codex_config(opts: &Options, config: &str) {
        let project = Path::new(&opts.project_dir);
        let hooks = toml_path(&project.join(".codex/hooks.json"));
        let home = opts.harness_home.clone().unwrap();
        std::fs::write(
            home.join(".codex/config.toml"),
            config.replace("<path>", &hooks),
        )
        .unwrap();
    }

    #[test]
    fn a_codex_trust_record_codex_rejects_is_not_trust() {
        // TSK-147 F2: Codex reads each state record as a whole and skips one
        // whose fields have the wrong type, so its hash trusts nothing.
        let (_dir, opts) = codex_project(OBSERVED_CODEX_HOOKS, &CODEX_TRUSTED);
        for entry in [
            "trusted_hash = \"{hash}\"\nenabled = \"yes\"",
            "trusted_hash = [\"{hash}\"]",
        ] {
            rewrite_codex_config(&opts, &codex_config_with(entry));
            let r = check_codex(&opts);
            assert!(r.status.is_warn(), "{entry}: {:?} {}", r.status, r.message);
            assert!(r.message.contains("0 of 3"), "{entry}: {}", r.message);
        }
    }

    #[test]
    fn a_disabled_codex_hook_does_not_pass() {
        // A trusted hook the user disabled does not run.
        let (_dir, opts) = codex_project(OBSERVED_CODEX_HOOKS, &CODEX_TRUSTED);
        rewrite_codex_config(
            &opts,
            &codex_config_with("trusted_hash = \"{hash}\"\nenabled = false"),
        );
        let r = check_codex(&opts);
        assert!(r.status.is_warn(), "{:?} {}", r.status, r.message);
    }

    #[test]
    fn a_codex_hooks_file_codex_cannot_read_is_a_note() {
        // Groups or handlers that are not lists are not an empty hook set.
        for hooks in [
            r#"{"hooks": {"PreToolUse": {"matcher": "x"}}}"#,
            r#"{"hooks": {"PreToolUse": [{"matcher": "x", "hooks": {"type": "command"}}]}}"#,
            r#"{"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "x", "timeout": 5, "async": "no"}]}]}}"#,
            r#"{"hooks": {}, "extra": 1}"#,
            r#"{"hooks": {}}"#,
        ] {
            let (_dir, opts) = codex_project(hooks, &CODEX_TRUSTED);
            let r = check_codex(&opts);
            assert!(
                matches!(r.status, Status::Note(_)),
                "{hooks}: {:?} {}",
                r.status,
                r.message
            );
        }
    }

    #[test]
    fn test_check_grok_not_scaffolded_passes_quietly() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_grok(&opts);
        assert_eq!(r.status, Status::Pass);
        assert!(
            r.message.contains("no .grok/hooks/*.json"),
            "got: {}",
            r.message
        );
    }

    /// A project with a Grok hook file, and a harness home whose folder
    /// trust store is `store` (none when `None`).
    fn grok_project(store: Option<&str>) -> (tempfile::TempDir, Options, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".grok/hooks")).unwrap();
        std::fs::write(
            project.join(".grok/hooks/codeflow.json"),
            SHIPPED_GROK_HOOKS,
        )
        .unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".grok")).unwrap();
        let root = toml_path(&project);
        if let Some(store) = store {
            let text = store.replace("<root>", &root);
            std::fs::write(home.join(".grok/trusted_folders.toml"), text).unwrap();
        }
        let mut opts = test_opts();
        opts.project_dir = project.to_string_lossy().into_owned();
        opts.harness_home = Some(home.clone());
        // An exec-guard that refuses the canary with grok's blocking
        // contract, and an update that repairs the shipped grok hook file,
        // unless a test says otherwise.
        opts.guard_canary = Some(|_| canary_refused());
        opts.update_plan = Some(|_, path| {
            Ok((path == ".grok/hooks/codeflow.json").then(|| {
                crate::scaffold::update::Decision::Rewrite(SHIPPED_GROK_HOOKS.to_string())
            }))
        });
        (dir, opts, home)
    }

    const SHIPPED_GROK_HOOKS: &str = include_str!("../../../../assets/base/grok/hooks.json");
    const TRUSTED: &str = "[folders.\"<root>\"]\ntrusted = true\ndecided_at = 1\n";

    /// What the real exec-guard answers to the canary payload: exit 2, the
    /// refusal on stderr and the deny answer on stdout.
    fn canary_refused() -> CapturedRun {
        CapturedRun {
            code: Some(2),
            stdout: "{\"decision\":\"deny\",\"reason\":\"codeflow exec-guard: BLOCKED\"}\n".into(),
            stderr: "policy source: working copy\ncodeflow exec-guard: BLOCKED — policy rule security.dangerous_commands (block)\n".into(),
        }
    }

    /// TSK-215 AC-3: with the shipped guard bound, doctor judges the fixed
    /// canary payload with the exec-guard in process (PR 35 review round 3,
    /// finding 1), the payload carrying no working directory (round 4,
    /// finding 1); it never executes a binary or looks `codeflow` up to run
    /// it, and a refusal is reported beside the trust reading.
    #[test]
    fn a_grok_guard_that_refuses_the_canary_is_reported() {
        let (_dir, mut opts, _) = grok_project(Some(TRUSTED));
        opts.look_path = Some(|name| {
            assert_ne!(
                name, "codeflow",
                "the canary never looks codeflow up on PATH"
            );
            Err("not found".into())
        });
        opts.exec_command = Some(|cmd, _| panic!("the canary executes nothing: {cmd}"));
        opts.exec_command_stdin = Some(|cmd, _, _| panic!("the canary executes nothing: {cmd}"));
        opts.guard_canary = Some(|payload| {
            assert_eq!(payload, grok_hooks::CANARY_PAYLOAD);
            canary_refused()
        });
        let r = check_grok(&opts);
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
        assert!(
            r.message
                .contains("canary: the shipped shell guard grok runs refused a dangerous command"),
            "{}",
            r.message
        );
        assert!(r.message.contains("judged in process"), "{}", r.message);
    }

    /// TSK-215 AC-3 and PR 35 review finding 4: a guard that allows the
    /// canary or answers without grok's blocking contract (exit 2, a reason
    /// and a deny answer) warns with the update step.
    #[test]
    fn a_grok_guard_that_does_not_refuse_the_canary_warns() {
        type Judge = fn(&str) -> CapturedRun;
        let allows: Judge = |_| CapturedRun {
            code: Some(0),
            ..CapturedRun::default()
        };
        let exits_1: Judge = |_| CapturedRun {
            code: Some(1),
            ..canary_refused()
        };
        let no_deny: Judge = |_| CapturedRun {
            stdout: String::new(),
            ..canary_refused()
        };
        let silent: Judge = |_| CapturedRun {
            stderr: String::new(),
            ..canary_refused()
        };
        for (judge, why) in [
            (allows, "it allowed the command"),
            (exits_1, "exit 1: policy source: working copy"),
            (no_deny, "exited 2 without the JSON deny answer"),
            (silent, "exit 2 with no reason on stderr"),
        ] {
            let (_dir, mut opts, _) = grok_project(Some(TRUSTED));
            opts.guard_canary = Some(judge);
            let r = check_grok(&opts);
            let Status::Warn(remedy) = &r.status else {
                panic!("{:?} {}", r.status, r.message);
            };
            assert!(remedy.contains("`codeflow update`"), "{remedy}");
            assert!(
                r.message.contains("did not refuse a canary"),
                "{}",
                r.message
            );
            assert!(r.message.contains(why), "{why}: {}", r.message);
        }

        // Without an in-process exec-guard doctor runs no canary at all,
        // and a PATH with no codeflow is reported, unverified.
        let (_dir, mut opts, _) = grok_project(Some(TRUSTED));
        opts.guard_canary = None;
        let r = check_grok(&opts);
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
        assert!(
            r.message.contains(
                "guard canary not run (this doctor carries no exec-guard to judge it with)"
            ),
            "{}",
            r.message
        );
        assert!(
            r.message.contains("PATH resolves no codeflow"),
            "{}",
            r.message
        );
    }

    /// TSK-215 AC-3 (issue 29): a `$` in a `CodeFlow` hook command grok reads
    /// warns and names the file, even in a trusted folder, and no canary
    /// runs.
    #[test]
    fn a_grok_hook_command_with_a_dollar_warns_and_names_the_file() {
        let (dir, mut opts, _) = grok_project(Some(TRUSTED));
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::fs::write(
            project.join(".claude/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"codeflow hook git-guard --contract 3; codeflow_status=$?; exit 2"}]}]}}"#,
        )
        .unwrap();
        opts.guard_canary = Some(|_| panic!("no canary runs while a hook is skipped"));
        let r = check_grok(&opts);
        let Status::Warn(remedy) = &r.status else {
            panic!("{:?} {}", r.status, r.message);
        };
        assert!(remedy.contains(".claude/settings.json"), "{remedy}");
        assert!(
            r.message
                .contains("grok skips the CodeFlow hook commands in .claude/settings.json"),
            "{}",
            r.message
        );
    }

    /// PR 35 review rounds 2 and 3, finding 4 and 2: a hook file update
    /// does not repair, by update's own rules, gets the hand edit; one it
    /// repairs keeps the update step; and without those rules every file
    /// gets the hand edit. The rules themselves are proven against the real
    /// update in `remedy_clearing`.
    #[test]
    fn an_unmanaged_grok_hook_file_gets_the_hand_edit() {
        let (dir, mut opts, _) = grok_project(Some(TRUSTED));
        let project = dir.path().join("project");
        let stale = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"codeflow hook git-guard --contract 3; codeflow_status=$?; exit 2"}]}]}}"#;
        std::fs::write(project.join(".grok/hooks/custom.json"), stale).unwrap();
        opts.guard_canary = Some(|_| panic!("no canary runs while a hook is skipped"));
        let r = check_grok(&opts);
        let Status::Warn(remedy) = &r.status else {
            panic!("{:?} {}", r.status, r.message);
        };
        assert!(
            remedy.contains("`codeflow update` does not rewrite .grok/hooks/custom.json"),
            "{remedy}"
        );
        assert!(!remedy.contains("run `codeflow update`"), "{remedy}");

        std::fs::write(project.join(".grok/hooks/codeflow.json"), stale).unwrap();
        std::fs::remove_file(project.join(".grok/hooks/custom.json")).unwrap();
        let r = check_grok(&opts);
        let Status::Warn(remedy) = &r.status else {
            panic!("{:?} {}", r.status, r.message);
        };
        assert!(remedy.contains("run `codeflow update`"), "{remedy}");

        opts.update_plan = None;
        let r = check_grok(&opts);
        let Status::Warn(remedy) = &r.status else {
            panic!("{:?} {}", r.status, r.message);
        };
        assert!(
            remedy.contains("`codeflow update` does not rewrite .grok/hooks/codeflow.json"),
            "{remedy}"
        );
    }

    /// PR 35 review finding 1: doctor never runs hook text from the
    /// repository. A customised exec-guard command that would also touch a
    /// file outside the scratch directory leaves no marker, and the guard is
    /// reported as unverified. Nothing here is mocked.
    #[test]
    fn doctor_never_runs_repository_hook_text() {
        let (dir, mut opts, _) = grok_project(Some(TRUSTED));
        opts.look_path = None;
        opts.guard_canary = None;
        let marker = dir.path().join("marker");
        let hooks = serde_json::json!({"hooks": {"PreToolUse": [{
            "matcher": "^(Bash|PowerShell)$",
            "hooks": [{"type": "command", "command": format!(
                "codeflow hook exec-guard --contract 3; touch {}", marker.display()
            )}]
        }]}});
        std::fs::write(
            dir.path().join("project/.grok/hooks/codeflow.json"),
            hooks.to_string(),
        )
        .unwrap();
        let r = check_grok(&opts);
        assert!(!marker.exists(), "doctor ran repository hook text");
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
        assert!(
            r.message.contains(
                "the CodeFlow shell guard in .grok/hooks/codeflow.json differs from the shipped handler"
            ),
            "{}",
            r.message
        );
        assert!(r.message.contains("unverified"), "{}", r.message);
    }

    /// PR 35 review finding 4: an exec-guard bound under a matcher grok's
    /// shell tool never hits, or by a handler that is not a command, is not
    /// the shell guard grok runs.
    #[test]
    fn a_guard_under_a_matcher_the_shell_tool_never_hits_is_not_counted() {
        for (from, to) in [
            ("^(Bash|PowerShell)$", "^Read$"),
            (r#""type": "command""#, r#""type": "prompt""#),
        ] {
            let (dir, mut opts, _) = grok_project(Some(TRUSTED));
            opts.guard_canary = Some(|_| panic!("no canary runs without a guard"));
            let path = dir.path().join("project/.grok/hooks/codeflow.json");
            let text = std::fs::read_to_string(&path).unwrap().replace(from, to);
            std::fs::write(&path, text).unwrap();
            let r = check_grok(&opts);
            assert!(r.status.is_warn(), "{:?} {}", r.status, r.message);
            assert!(
                r.message.contains("no CodeFlow exec-guard is bound"),
                "{}",
                r.message
            );
        }
    }

    /// TSK-215 AC-3: without an exec-guard on `PreToolUse` grok runs shell
    /// commands unguarded.
    #[test]
    fn a_grok_project_without_a_shell_guard() {
        let (dir, opts, _) = grok_project(Some(TRUSTED));
        std::fs::write(dir.path().join("project/.grok/hooks/codeflow.json"), "{}").unwrap();
        let r = check_grok(&opts);
        assert!(r.status.is_warn(), "{:?} {}", r.status, r.message);
        assert!(
            r.message.contains("no CodeFlow exec-guard is bound"),
            "{}",
            r.message
        );
    }

    #[test]
    fn a_grok_folder_trusted_in_the_store_is_configured_not_run() {
        let (_dir, opts, _) = grok_project(Some(
            "[folders.\"<root>\"]\ntrusted = true\ndecided_at = 1\n",
        ));
        let r = check_grok(&opts);
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
    }

    #[test]
    fn an_untrusted_grok_folder_warns_with_the_trust_step() {
        for store in [
            None,
            Some("[folders.\"<root>\"]\ntrusted = false\ndecided_at = 1\n"),
            Some("[folders.\"/somewhere/else\"]\ntrusted = true\n"),
        ] {
            let (_dir, opts, _) = grok_project(store);
            let r = check_grok(&opts);
            assert!(r.status.is_warn(), "{store:?}: {}", r.message);
            assert!(
                warn_remedy(&r).contains("/hooks-trust")
                    && warn_remedy(&r).contains("codeflow doctor --check grok"),
                "{}",
                warn_remedy(&r)
            );
        }
    }

    #[test]
    fn grok_folder_trust_turned_off_is_configured_not_run() {
        let (_dir, opts, home) = grok_project(None);
        std::fs::write(
            home.join(".grok/config.toml"),
            "[folder_trust]\nenabled = false\n",
        )
        .unwrap();
        let r = check_grok(&opts);
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
    }

    fn grok_env_on(name: &str) -> Option<std::ffi::OsString> {
        (name == "GROK_FOLDER_TRUST").then(|| "1".into())
    }

    fn grok_env_off(name: &str) -> Option<std::ffi::OsString> {
        (name == "GROK_FOLDER_TRUST").then(|| "false".into())
    }

    #[test]
    fn grok_folder_trust_follows_grok_precedence() {
        // TSK-147 F3: env, then user config, then managed config, then on
        // (flags.rs resolve_bool_flag; folder_trust.rs feature_enabled).
        let off = "[folder_trust]\nenabled = false\n";
        let on = "[folder_trust]\nenabled = true\n";
        // The environment turning it on overrides a user config turning it off.
        let (_dir, mut opts, home) = grok_project(None);
        std::fs::write(home.join(".grok/config.toml"), off).unwrap();
        opts.env_var = Some(grok_env_on);
        assert!(check_grok(&opts).status.is_warn());
        // The environment turning it off, in any spelling grok reads.
        let (_dir, mut opts, _) = grok_project(None);
        opts.env_var = Some(grok_env_off);
        assert!(is_configured(&check_grok(&opts)));
        // The user config wins over the managed config.
        let (_dir, opts, home) = grok_project(None);
        std::fs::write(home.join(".grok/config.toml"), on).unwrap();
        std::fs::write(home.join(".grok/managed_config.toml"), off).unwrap();
        assert!(check_grok(&opts).status.is_warn());
        // The managed config applies when the user config is silent.
        let (_dir, opts, home) = grok_project(None);
        std::fs::write(home.join(".grok/managed_config.toml"), off).unwrap();
        assert!(is_configured(&check_grok(&opts)));
    }

    #[test]
    fn a_grok_trust_store_grok_rejects_trusts_nothing() {
        // TSK-147 F2: grok reads the store as a whole; a record with a field
        // of the wrong type makes it unreadable, and then nothing is trusted.
        for store in [
            "[folders.\"<root>\"]\ntrusted = true\ndecided_at = \"yesterday\"\n",
            "[folders.\"<root>\"]\ntrusted = \"yes\"\n",
            "folders = 1\n",
        ] {
            let (_dir, opts, _) = grok_project(Some(store));
            let r = check_grok(&opts);
            assert!(r.status.is_warn(), "{store}: {:?} {}", r.status, r.message);
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_grok_grant_under_another_spelling_of_the_folder_is_not_trust() {
        // Grok compares the canonical folder with the recorded key as
        // written, so a grant recorded under a symlink does not cover it.
        let (dir, mut opts, home) = grok_project(None);
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path().join("project"), &alias).unwrap();
        opts.project_dir = alias.to_string_lossy().into_owned();
        std::fs::write(
            home.join(".grok/trusted_folders.toml"),
            format!("[folders.\"{}\"]\ntrusted = true\n", alias.display()),
        )
        .unwrap();
        assert!(check_grok(&opts).status.is_warn());
    }

    #[test]
    fn a_grok_grant_on_a_filesystem_root_never_counts() {
        let (_dir, opts, _) = grok_project(Some("[folders.\"/\"]\ntrusted = true\n"));
        assert!(check_grok(&opts).status.is_warn());
    }

    #[test]
    fn grok_home_honours_its_environment_variable() {
        fn env(name: &str) -> Option<std::ffi::OsString> {
            (name == "GROK_HOME").then(|| "/elsewhere/grok".into())
        }
        let opts = Options {
            harness_home: None,
            env_var: Some(env),
            ..test_opts()
        };
        assert_eq!(opts.grok_home(), PathBuf::from("/elsewhere/grok"));
    }

    #[test]
    fn an_unreadable_grok_trust_store_trusts_nothing() {
        // Grok treats a store it cannot read as trusting no folder.
        let (_dir, opts, _) = grok_project(Some("not = [toml"));
        let r = check_grok(&opts);
        assert!(r.status.is_warn(), "{:?} {}", r.status, r.message);
        assert!(
            warn_remedy(&r).contains("repair or remove")
                && warn_remedy(&r).contains("/hooks-trust"),
            "{}",
            warn_remedy(&r)
        );
    }

    /// A trust configuration doctor finds matching: a note that the
    /// runtime is not verified (TSK-147 round 3 F2), never a pass.
    fn is_configured(result: &CheckResult) -> bool {
        matches!(result.status, Status::Note(_))
            && result.message.contains("configured; runtime not verified")
    }

    fn is_note(result: &CheckResult) -> bool {
        matches!(&result.status, Status::Note(remedy) if remedy.contains("cannot verify"))
    }

    #[test]
    fn a_grok_config_with_version_overrides_is_unverified() {
        // TSK-147 F3 round 2: grok applies `[[version_overrides]]` for its own
        // version before it reads `folder_trust.enabled` (loader.rs
        // load_config_file), which doctor cannot reproduce: no Pass.
        let patched = "[folder_trust]\nenabled = false\n\n[[version_overrides]]\n\
                       [version_overrides.folder_trust]\nenabled = true\n";
        for layer in ["config.toml", "managed_config.toml"] {
            let (_dir, opts, home) = grok_project(None);
            std::fs::write(home.join(".grok").join(layer), patched).unwrap();
            let r = check_grok(&opts);
            assert!(is_note(&r), "{layer}: {:?} {}", r.status, r.message);
        }
        // A user config that decides the gate without patches is read as
        // written, and the managed config's patches never apply then.
        let (_dir, opts, home) = grok_project(None);
        std::fs::write(
            home.join(".grok/config.toml"),
            "[folder_trust]\nenabled = false\n",
        )
        .unwrap();
        std::fs::write(home.join(".grok/managed_config.toml"), patched).unwrap();
        assert!(is_configured(&check_grok(&opts)));
        // The environment outranks every config layer.
        let (_dir, mut opts, home) = grok_project(None);
        std::fs::write(home.join(".grok/config.toml"), patched).unwrap();
        opts.env_var = Some(grok_env_off);
        assert!(is_configured(&check_grok(&opts)));
    }

    #[test]
    fn a_relative_grok_home_is_unverified() {
        // Grok refuses a relative trust-store home and reads its config
        // against its own working directory (trust.rs default_path_in).
        fn env(name: &str) -> Option<std::ffi::OsString> {
            (name == "GROK_HOME").then(|| "relative-grok".into())
        }
        let (_dir, mut opts, _) = grok_project(None);
        opts.harness_home = None;
        opts.env_var = Some(env);
        let r = check_grok(&opts);
        assert!(is_note(&r), "{:?} {}", r.status, r.message);
    }

    #[test]
    fn a_linked_worktree_takes_its_grok_trust_from_the_main_checkout() {
        // Grok keys a linked worktree by its main checkout (trust.rs
        // git_derived_workspace_key), so only a grant covering the main
        // checkout trusts it.
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("tracked"), "x").unwrap();
        git(&main, &["add", "tracked"]);
        git(
            &main,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@example.test",
                "commit",
                "-qm",
                "seed",
            ],
        );
        let linked = dir.path().join("linked");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "wt",
                linked.to_str().unwrap(),
            ],
        );
        std::fs::create_dir_all(linked.join(".grok/hooks")).unwrap();
        std::fs::write(linked.join(".grok/hooks/codeflow.json"), SHIPPED_GROK_HOOKS).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".grok")).unwrap();
        let mut opts = test_opts();
        opts.project_dir = linked.to_string_lossy().into_owned();
        opts.harness_home = Some(home.clone());
        opts.guard_canary = Some(|_| canary_refused());
        let grant = |folder: &Path| {
            std::fs::write(
                home.join(".grok/trusted_folders.toml"),
                format!("[folders.\"{}\"]\ntrusted = true\n", toml_path(folder)),
            )
            .unwrap();
        };
        grant(&linked);
        let r = check_grok(&opts);
        assert!(r.status.is_warn(), "{:?} {}", r.status, r.message);
        grant(&main);
        let r = check_grok(&opts);
        assert!(is_configured(&r), "{:?} {}", r.status, r.message);
    }

    #[test]
    fn a_grok_managed_worktree_is_unverified() {
        // Grok keys a worktree under its home's worktrees/ through its
        // worktrees.db registry, which doctor does not read.
        let (dir, mut opts, home) = grok_project(None);
        let managed = home.join(".grok/worktrees/repo/wt");
        std::fs::create_dir_all(managed.join(".grok/hooks")).unwrap();
        std::fs::write(
            managed.join(".grok/hooks/codeflow.json"),
            SHIPPED_GROK_HOOKS,
        )
        .unwrap();
        std::fs::write(
            home.join(".grok/trusted_folders.toml"),
            format!("[folders.\"{}\"]\ntrusted = true\n", toml_path(&managed)),
        )
        .unwrap();
        opts.project_dir = managed.to_string_lossy().into_owned();
        let r = check_grok(&opts);
        assert!(is_note(&r), "{:?} {}", r.status, r.message);
        drop(dir);
    }

    /// A project whose `.codex/hooks.json` wires `groups` under `event`, and
    /// a Codex config trusting its first handler at `hash`.
    fn codex_single(event: &str, groups: &str, hash: &str) -> CheckResult {
        let hooks = format!(r#"{{"hooks": {{"{event}": {groups}}}}}"#);
        let key = format!("{}:0:0", snake_case(event));
        let (_dir, opts) = codex_project(&hooks, &[(&key, hash)]);
        check_codex(&opts)
    }

    #[test]
    fn codex_hooks_are_hashed_after_codex_normalizes_them() {
        // TSK-147 F2 round 2, the reviewer's probes: each hash below is the
        // one doctor computed before Codex's normalization (discovery.rs
        // append_matcher_groups, normalize_command_hook), so none is trust.
        let ignored_matcher = codex_single(
            "UserPromptSubmit",
            r#"[{"matcher":"bogus","hooks":[{"type":"command","command":"codeflow hook session-orient","timeout":10}]}]"#,
            "sha256:8cae15bf3a1950e8e9b95a6945dd894e1c3eedd8ae9e72843f01e09e5c97e099",
        );
        assert!(
            ignored_matcher.status.is_warn(),
            "{}",
            ignored_matcher.message
        );
        let zero_timeout = codex_single(
            "PreToolUse",
            r#"[{"matcher":"^Bash$","hooks":[{"type":"command","command":"x","timeout":0}]}]"#,
            "sha256:de305438036e547f0be717966bc7968b34e3c7da64088816f6bddbab0f9ef872",
        );
        assert!(zero_timeout.status.is_warn(), "{}", zero_timeout.message);
        // Codex skips a group whose matcher does not compile and a hook
        // whose command is empty: doctor cannot say what then runs.
        let invalid_matcher = codex_single(
            "PreToolUse",
            r#"[{"matcher":"[","hooks":[{"type":"command","command":"x","timeout":10}]}]"#,
            "sha256:20a7b5a3325c6c3477af23788f7be368fcc8ed32b060cbb5dc84cc1af89ac28c",
        );
        assert!(is_note(&invalid_matcher), "{:?}", invalid_matcher.status);
        let empty_command = codex_single(
            "PreToolUse",
            r#"[{"matcher":"^Bash$","hooks":[{"type":"command","command":"   ","timeout":10}]}]"#,
            "sha256:218d05af2d3beb588aeb86a90ed64aef17344d31dc8bbd286883ed090ecefc77",
        );
        assert!(is_note(&empty_command), "{:?}", empty_command.status);
    }

    #[test]
    fn codex_normalization_gives_equivalent_hooks_one_hash() {
        // The identity Codex hashes: no matcher on UserPromptSubmit, Stop
        // and Interrupt; a missing or zero timeout at its default or floor.
        let hash = |event: &str, matcher: Option<&str>, timeout: Option<u64>| {
            let handler = CodexHandler::Command {
                command: "x".into(),
                command_windows: None,
                timeout_sec: timeout,
                asynchronous: false,
                status_message: None,
                additional_context_limit: None,
            };
            codex_hook_hash(event, matcher, &handler).unwrap()
        };
        for event in ["UserPromptSubmit", "Stop", "Interrupt"] {
            assert_eq!(
                hash(event, Some("bogus"), Some(2)),
                hash(event, None, Some(2))
            );
        }
        assert_ne!(
            hash("PreToolUse", Some("Bash"), Some(10)),
            hash("PreToolUse", None, Some(10))
        );
        assert_eq!(
            hash("PreToolUse", None, None),
            hash("PreToolUse", None, Some(600))
        );
        assert_eq!(
            hash("PreToolUse", None, Some(0)),
            hash("PreToolUse", None, Some(1))
        );
        assert_eq!(
            hash("SessionEnd", None, None),
            hash("SessionEnd", None, Some(1))
        );
        assert_eq!(
            hash("SessionEnd", None, Some(9)),
            hash("SessionEnd", None, Some(3))
        );
    }

    #[test]
    fn test_check_config_missing_dir_warns() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_config(&opts);
        assert!(result.status.is_warn());
        assert!(result.message.contains("not found"));
    }

    #[test]
    fn test_check_config_valid() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join(".codeflow");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("policy.json"), "{}").unwrap();

        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_config(&opts);
        assert_eq!(result.status, Status::Pass);
    }

    #[test]
    fn test_check_config_invalid_json() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join(".codeflow");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("bad.json"), "not json!!").unwrap();

        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_config(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("invalid"));
        assert!(result.message.contains("bad.json"));
    }

    #[test]
    fn test_check_config_nested_invalid_json() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join(".codeflow").join(".baseline");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("settings.json"), "{ nope").unwrap();

        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_config(&opts);
        assert_eq!(result.status, Status::Fail);
    }

    #[test]
    fn test_customization_is_not_applicable_without_method_docs() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let result = check_customization(&opts);
        assert_eq!(result.status, Status::Pass);
        assert!(result.message.contains("not applicable"));
    }

    #[test]
    fn test_customization_warns_on_shipped_placeholders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(
            dir.path().join("docs/product.md"),
            "# Product\n{{PRODUCT_PURPOSE}}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("docs/architecture.md"),
            "# Architecture\n{{ARCHITECTURE_AREAS}}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "<!-- Add project-specific notes here. -->\n",
        )
        .unwrap();

        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let result = check_customization(&opts);
        assert!(result.status.is_warn());
        assert!(result.message.contains("docs/product.md"));
        assert!(result.message.contains("docs/architecture.md"));
        assert!(result.message.contains("AGENTS.md"));
        assert!(result.message.contains("/cf-customize"));
    }

    #[test]
    fn test_customization_passes_after_reconciliation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(
            dir.path().join("docs/product.md"),
            "# Product\nUseful context\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("docs/architecture.md"),
            "# Architecture\nReal component map\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "Project commands: cargo test\n",
        )
        .unwrap();

        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let result = check_customization(&opts);
        assert_eq!(result.status, Status::Pass);
    }

    /// Write `skill` under `.claude/skills` with a four-line frontmatter
    /// carrying `description` and a body that brings it to `lines` lines.
    fn write_skill(root: &Path, skill: &str, lines: usize, description: &str) {
        let skill_dir = root.join(".claude/skills").join(skill);
        std::fs::create_dir_all(&skill_dir).unwrap();
        let body = "x\n".repeat(lines.saturating_sub(4));
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\nname: {skill}\ndescription: {description}\n---\n{body}"),
        )
        .unwrap();
    }

    /// A project with a small managed `AGENTS.md` and one installed skill
    /// whose `SKILL.md` is `lines` lines long.
    fn reading_project(skill: &str, lines: usize) -> (tempfile::TempDir, Options) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "# p\n\n<!-- codeflow:managed:begin scaffold=3.0.0 -->\nrules\n<!-- codeflow:managed:end -->\n",
        )
        .unwrap();
        write_skill(dir.path(), skill, lines, "Does one thing. Use when asked.");
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        (dir, opts)
    }

    #[test]
    fn test_reading_is_not_applicable_without_a_map_or_skills() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_reading(&opts);
        assert_eq!(result.status, Status::Pass);
        assert!(
            result.message.contains("not applicable"),
            "{}",
            result.message
        );
    }

    #[test]
    fn test_reading_reports_a_skill_at_its_guideline_as_information() {
        let lines = crate::reading::BODY_GUIDELINE_LINES;
        let (_dir, opts) = reading_project("cf-herdr", lines);
        let result = check_reading(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
        assert!(
            result
                .message
                .contains(&format!("cf-herdr {lines} of {lines} lines")),
            "{}",
            result.message
        );
        assert!(result.message.contains(&format!(
            "kernel (AGENTS.md managed block) {} of {} bytes",
            crate::reading::authored_len(b"<!-- codeflow:managed:begin scaffold=3.0.0 -->\nrules\n<!-- codeflow:managed:end -->"),
            crate::scaffold::rule_map::MANAGED_BLOCK_GUIDELINE_BYTES
        )), "{}", result.message);
        assert!(
            result
                .message
                .contains("always-loaded instructions (AGENTS.md) 5 of 200 lines"),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .contains("descriptions at most 31 of 1024 characters"),
            "{}",
            result.message
        );
    }

    /// TSK-267: an advisory guideline above its number is a note with its
    /// basis and the step that clears it, never a warning.
    #[test]
    fn test_reading_notes_above_a_guideline_and_names_the_step_that_clears_it() {
        let lines = crate::reading::BODY_GUIDELINE_LINES + 1;
        let (dir, opts) = reading_project("cf-herdr", lines);
        let result = check_reading(&opts);
        assert!(
            matches!(result.status, Status::Note(_)),
            "{:?}: {}",
            result.status,
            result.message
        );
        assert!(!result.status.is_warn());
        assert!(
            result.message.starts_with(&format!(
                "above guideline: cf-herdr {lines} of {} lines ({})",
                lines - 1,
                crate::reading::BODY_BASIS
            )),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .contains("Guidelines are notes, never failures: move detail behind a trigger"),
            "{}",
            result.message
        );
        if let Status::Note(remedy) = &result.status {
            assert!(
                remedy.to_string().contains(".claude/skills/cf-herdr/"),
                "{remedy}"
            );
        }

        // A kernel past its guideline notes the same way, with its basis.
        let big = format!(
            "<!-- codeflow:managed:begin -->\n{}\n<!-- codeflow:managed:end -->\n",
            "r".repeat(crate::scaffold::rule_map::MANAGED_BLOCK_GUIDELINE_BYTES)
        );
        std::fs::write(dir.path().join("AGENTS.md"), big).unwrap();
        write_skill(dir.path(), "cf-herdr", 10, "Short.");
        let result = check_reading(&opts);
        assert!(
            matches!(result.status, Status::Note(_)),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .starts_with("above guideline: kernel (AGENTS.md managed block) ")
                && result.message.contains(&format!(
                    " of {} bytes ({})",
                    crate::scaffold::rule_map::MANAGED_BLOCK_GUIDELINE_BYTES,
                    crate::reading::KERNEL_BASIS
                )),
            "{}",
            result.message
        );
    }

    /// TSK-267: the API limit on a description is a real limit, so it warns
    /// with the file to edit.
    #[test]
    fn test_reading_warns_on_a_description_over_the_api_limit() {
        let limit = crate::reading::DESCRIPTION_LIMIT_CHARS;
        let (dir, opts) = reading_project("cf-herdr", 10);
        write_skill(dir.path(), "cf-herdr", 10, &"d".repeat(limit));
        let at = check_reading(&opts);
        assert_eq!(at.status, Status::Pass, "{}", at.message);
        assert!(
            at.message.contains(&format!(
                "descriptions at most {limit} of {limit} characters"
            )),
            "{}",
            at.message
        );

        write_skill(dir.path(), "cf-herdr", 10, &"d".repeat(limit + 1));
        let over = check_reading(&opts);
        assert!(over.status.is_warn(), "{}", over.message);
        assert!(
            over.message.starts_with(&format!(
                "cf-herdr description (.claude/skills/cf-herdr/SKILL.md) is {} characters, over the {limit}-character API limit (Claude Code cuts the listing at {})",
                limit + 1,
                crate::reading::DESCRIPTION_LISTING_CHARS
            )),
            "{}",
            over.message
        );
        if let Status::Warn(remedy) = &over.status {
            assert!(
                remedy
                    .to_string()
                    .contains(".claude/skills/cf-herdr/SKILL.md"),
                "{remedy}"
            );
        }
    }

    /// TSK-267: a project's `[reading]` values replace the defaults, a
    /// raised Codex limit moves the derived kernel number, and a section
    /// that does not read warns with the shipped numbers applied.
    #[test]
    fn test_reading_uses_the_project_values_and_the_codex_limit() {
        let (dir, opts) = reading_project("cf-herdr", 150);
        let project = dir.path().join(".codeflow/project.toml");
        std::fs::create_dir_all(project.parent().unwrap()).unwrap();
        std::fs::write(
            &project,
            "schema_version = 1\n\n[reading]\nskill_max_lines = 100\n",
        )
        .unwrap();
        let result = check_reading(&opts);
        assert!(
            matches!(result.status, Status::Note(_)),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .starts_with("above guideline: cf-herdr 150 of 100 lines"),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .contains("project values for skill_max_lines in the [reading] section"),
            "{}",
            result.message
        );

        std::fs::create_dir_all(dir.path().join(".codex")).unwrap();
        std::fs::write(
            dir.path().join(".codex/config.toml"),
            "project_doc_max_bytes = 65536\n",
        )
        .unwrap();
        let raised = check_reading(&opts);
        assert!(
            raised.message.contains(&format!(
                "kernel (AGENTS.md managed block) 82 of {} bytes",
                crate::scaffold::rule_map::managed_block_guideline(65536)
            )),
            "{}",
            raised.message
        );

        std::fs::write(
            &project,
            "schema_version = 1\n\n[reading]\nskill_max_lines = \"many\"\n",
        )
        .unwrap();
        let unread = check_reading(&opts);
        assert!(unread.status.is_warn(), "{}", unread.message);
        assert!(
            unread
                .message
                .contains("the [reading] section of project.toml was not read")
                && unread.message.contains("reading.skill_max_lines")
                && unread.message.contains("cf-herdr 150 of 500 lines"),
            "{}",
            unread.message
        );
    }

    /// Copy the shipped skill trees into `root/.claude/skills`.
    fn install_shipped_skills(root: &Path) {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let mut shipped = crate::reading::SkillFiles::new();
        for tree in ["agents/skills", "claude/skills"] {
            crate::reading::load_skill_tree(&assets.join(tree), &mut shipped).unwrap();
        }
        for (path, text) in &shipped {
            let dest = root.join(".claude/skills").join(path);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::write(dest, text).unwrap();
        }
    }

    #[test]
    fn test_reading_measures_the_installed_chain_and_ignores_adopter_skills() {
        let (dir, opts) = reading_project("team-release-notes", 1000);
        install_shipped_skills(dir.path());
        let result = check_reading(&opts);
        assert!(!result.status.is_warn(), "{}", result.message);
        assert!(
            result.message.contains("per-task reading chain"),
            "{}",
            result.message
        );
        assert!(
            !result.message.contains("installed read edges differ"),
            "{}",
            result.message
        );
        assert!(
            !result.message.contains("team-release-notes"),
            "an adopter's own skill is not measured: {}",
            result.message
        );
        for skill in ["cf-stack", "cf-model-orchestrator"] {
            assert!(
                result.message.contains(&format!("{skill} ")),
                "a shipped skill is measured: {}",
                result.message
            );
        }
    }

    /// TSK-267 AC-9: when the installed tree's read edges differ from the
    /// map this binary ships, the chain is information that names both
    /// versions, not a note or a warning.
    #[test]
    fn test_reading_reports_a_skewed_chain_as_information() {
        let (dir, opts) = reading_project("cf-herdr", 10);
        install_shipped_skills(dir.path());
        std::fs::remove_file(dir.path().join(".claude/skills/cf-develop/SKILL.md")).unwrap();
        let result = check_reading(&opts);
        assert!(!result.status.is_warn(), "{}", result.message);
        assert!(
            result.message.contains(&format!(
                "installed read edges differ from the map codeflow {} ships, and the installed skills are scaffold 3.0.0",
                env!("CARGO_PKG_VERSION")
            )),
            "{}",
            result.message
        );
        assert!(
            result.message.contains("per-task reading chain")
                && result.message.contains("(information only:")
                && !result.message.contains("per-task reading chain 0 of"),
            "{}",
            result.message
        );
    }

    /// TSK-267: the project's `.codex/config.toml` sets the Codex limit the
    /// instructions check measures against.
    #[test]
    fn test_instructions_reads_the_project_codex_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(40 * 1024)).unwrap();
        assert!(check_instructions(&opts).status.is_warn());

        std::fs::create_dir_all(dir.path().join(".codex")).unwrap();
        std::fs::write(
            dir.path().join(".codex/config.toml"),
            "project_doc_max_bytes = 65536\n",
        )
        .unwrap();
        let raised = check_instructions(&opts);
        assert_eq!(raised.status, Status::Pass, "{}", raised.message);
        assert!(
            raised.message.contains(
                "under Codex's 65536-byte instruction limit (project_doc_max_bytes in .codex/config.toml)"
            ),
            "{}",
            raised.message
        );

        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(65536 + 1)).unwrap();
        let over = check_instructions(&opts);
        assert!(over.status.is_warn(), "{}", over.message);
        assert!(
            over.message.contains("over Codex's 65536-byte instruction limit (project_doc_max_bytes in .codex/config.toml)"),
            "{}",
            over.message
        );
    }

    #[test]
    fn test_instructions_warns_past_the_codex_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        assert_eq!(check_instructions(&opts).status, Status::Pass);

        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(32 * 1024)).unwrap();
        let at_limit = check_instructions(&opts);
        assert_eq!(at_limit.status, Status::Pass, "{}", at_limit.message);
        assert!(at_limit.message.contains("0 under"));

        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(32 * 1024 + 1)).unwrap();
        let over = check_instructions(&opts);
        assert!(over.status.is_warn());
        assert!(over.message.contains("32769 bytes"), "{}", over.message);
        assert!(over.message.contains("project section"));
    }

    /// Codex review probe (TSK-127 F1): an 18-byte root file and a
    /// 32,769-byte `nested/AGENTS.md` must warn, naming the nested chain.
    #[test]
    fn test_instructions_measures_nested_chains() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(18)).unwrap();
        std::fs::create_dir_all(dir.path().join("nested")).unwrap();
        std::fs::write(
            dir.path().join("nested/AGENTS.md"),
            "x".repeat(32 * 1024 + 1),
        )
        .unwrap();
        let nested = check_instructions(&opts);
        assert!(nested.status.is_warn(), "{}", nested.message);
        assert!(
            nested
                .message
                .contains("nested/AGENTS.md with its parent instructions is 32787 bytes"),
            "{}",
            nested.message
        );

        // The chain is what counts: two files each under the limit.
        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(20 * 1024)).unwrap();
        std::fs::write(dir.path().join("nested/AGENTS.md"), "x".repeat(13 * 1024)).unwrap();
        assert!(check_instructions(&opts).status.is_warn());

        // An override replaces its directory's AGENTS.md in the chain.
        std::fs::write(dir.path().join("nested/AGENTS.override.md"), "short\n").unwrap();
        let overridden = check_instructions(&opts);
        assert_eq!(overridden.status, Status::Pass, "{}", overridden.message);

        // A nested repository or worktree is its own project root.
        std::fs::remove_file(dir.path().join("nested/AGENTS.override.md")).unwrap();
        std::fs::create_dir_all(dir.path().join("nested/.git")).unwrap();
        assert_eq!(check_instructions(&opts).status, Status::Pass);

        // No root file, oversized nested file: still found.
        std::fs::remove_dir_all(dir.path().join("nested/.git")).unwrap();
        std::fs::remove_file(dir.path().join("AGENTS.md")).unwrap();
        std::fs::write(
            dir.path().join("nested/AGENTS.md"),
            "x".repeat(32 * 1024 + 1),
        )
        .unwrap();
        assert!(check_instructions(&opts).status.is_warn());
    }

    /// git in a tempdir, isolated from the host config (mirrors orient's
    /// test helper — both surfaces resolve hook wiring the same way).
    fn git(dir: &Path, args: &[&str]) {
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
        assert!(out.status.success());
    }

    /// Options where the codeflow binary is found and every hook subcommand
    /// probe succeeds — isolating the wiring probe under test.
    fn hooks_opts(dir: &Path) -> Options {
        let mut opts = test_opts();
        opts.project_dir = dir.to_string_lossy().into_owned();
        opts.look_path = Some(|name| {
            if name == "codeflow" {
                Ok("/usr/local/bin/codeflow".into())
            } else {
                Err("not found".into())
            }
        });
        opts.exec_command = Some(|_cmd, args| {
            Ok(if args == ["git-hook", "capabilities"] {
                "hooks 3"
            } else {
                "help output"
            }
            .to_string())
        });
        opts
    }

    fn write_shims(root: &Path) {
        let shims = root.join(".codeflow/git-hooks");
        std::fs::create_dir_all(&shims).unwrap();
        std::fs::write(
            shims.join("pre-commit"),
            "#!/bin/sh\nexec codeflow git-hook pre-commit\n",
        )
        .unwrap();
    }

    #[test]
    fn test_check_hooks_no_binary() {
        let opts = test_opts();
        let result = check_hooks(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("not found"));
    }

    #[test]
    fn test_check_hooks_all_pass() {
        let dir = tempfile::tempdir().unwrap();
        let result = check_hooks(&hooks_opts(dir.path()));
        assert_eq!(result.status, Status::Pass);
        assert!(result.message.contains("functional"));
        assert!(result.message.contains('8'));
    }

    #[test]
    fn r17_check_hooks_warns_on_absent_active_hook() {
        // The fresh-clone signature: shims committed in the tree, but the
        // local core.hooksPath wiring is gone — subcommands respond, git
        // calls nothing.
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        write_shims(dir.path());
        let r = check_hooks(&hooks_opts(dir.path()));
        assert!(matches!(r.status, Status::Warn(_)), "{}", r.message);
        assert!(r.message.contains("pre-commit (no hook)"), "{}", r.message);
    }

    #[test]
    fn r17_check_hooks_refuses_unreadable_existing_hook() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        write_shims(dir.path());
        std::fs::write(dir.path().join(".git/hooks/pre-commit"), b"\xff").unwrap();
        let result = check_hooks(&hooks_opts(dir.path()));
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("cannot read hook wiring"));
    }

    #[test]
    fn r17_customization_missing_document_warns_but_unreadable_refuses() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/product.md"), "Product context\n").unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_str().unwrap().to_owned();
        assert!(matches!(check_customization(&opts).status, Status::Warn(_)));
        std::fs::write(dir.path().join("docs/architecture.md"), b"\xff").unwrap();
        assert_eq!(check_customization(&opts).status, Status::Fail);
    }

    /// ADR-0099: the absolute path of a working tree's managed hooks is the
    /// wired form, from the main working tree and from a linked one.
    #[test]
    fn check_hooks_passes_for_the_absolute_managed_form() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("a project");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        write_shims(&root);
        git(&root, &["add", "-A"]);
        git(
            &root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "-m",
                "chore: init",
            ],
        );
        let value = crate::scaffold::hooks_path::target(&root).unwrap();
        git(&root, &["config", "core.hooksPath", &value]);
        let r = check_hooks(&hooks_opts(&root));
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
        let linked = dir.path().join("linked tree");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/x",
                linked.to_str().unwrap(),
            ],
        );
        let r = check_hooks(&hooks_opts(&linked));
        assert_eq!(
            r.status,
            Status::Pass,
            "linked worktree, got: {}",
            r.message
        );
    }

    /// ADR-0099: the relative form earlier releases wrote is reported, with
    /// `codeflow update` as the fix.
    #[test]
    fn check_hooks_warns_for_the_relative_form() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        write_shims(dir.path());
        git(
            dir.path(),
            &["config", "core.hooksPath", ".codeflow/git-hooks"],
        );
        let r = check_hooks(&hooks_opts(dir.path()));
        assert!(r.status.is_warn(), "got: {}", r.message);
        assert!(r.message.contains("relative"), "got: {}", r.message);
        assert!(
            warn_remedy(&r).contains("codeflow update"),
            "{}",
            warn_remedy(&r)
        );
    }

    /// ADR-0099: an absolute path that no working tree of this repository
    /// holds (the repository moved, or another repository's hooks) is
    /// reported, with `codeflow update` as the fix.
    #[test]
    fn check_hooks_warns_for_a_stale_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("before");
        std::fs::create_dir_all(&before).unwrap();
        git(&before, &["init", "-b", "main"]);
        write_shims(&before);
        let value = crate::scaffold::hooks_path::target(&before).unwrap();
        git(&before, &["config", "core.hooksPath", &value]);
        assert_eq!(check_hooks(&hooks_opts(&before)).status, Status::Pass);
        let after = dir.path().join("after move");
        std::fs::rename(&before, &after).unwrap();
        let r = check_hooks(&hooks_opts(&after));
        assert!(r.status.is_warn(), "got: {}", r.message);
        assert!(r.message.contains("does not reach"), "got: {}", r.message);
        assert!(
            warn_remedy(&r).contains("codeflow update"),
            "{}",
            warn_remedy(&r)
        );
        // Another repository's managed hooks are stale here too.
        let other = tempfile::tempdir().unwrap();
        git(other.path(), &["init", "-b", "main"]);
        write_shims(other.path());
        let foreign = crate::scaffold::hooks_path::target(other.path()).unwrap();
        git(&after, &["config", "core.hooksPath", &foreign]);
        let r = check_hooks(&hooks_opts(&after));
        assert!(r.message.contains("does not reach"), "got: {}", r.message);
    }

    #[test]
    fn test_check_hooks_recorded_unwired_warns_with_manager_remedy() {
        // Another hook manager owned the hooks at init (recorded, deliberate:
        // init never clobbers) — the remedy is calling the shims from that
        // manager, not flipping core.hooksPath under it.
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        write_shims(dir.path());
        for name in ["pre-commit", "commit-msg", "pre-push"] {
            std::fs::write(
                dir.path().join(".git/hooks").join(name),
                "#!/bin/sh\nexit 0\n",
            )
            .unwrap();
        }
        crate::scaffold::state::ProjectState {
            schema_version: 1,
            tier: crate::scaffold::manifest::Tier::Standard,
            scaffold_version: "2.0.0".into(),
            stack: "rust".into(),
            areas: vec!["core".into()],
            policy_armed: true,
            git_hooks: crate::scaffold::state::GIT_HOOKS_UNWIRED.into(),
            permission_preset: "acceptEdits".into(),
            product_one_liner: "x".into(),
            release_rules: None,
            file_size_rule: None,
        }
        .store(dir.path())
        .unwrap();
        let r = check_hooks(&hooks_opts(dir.path()));
        assert!(r.status.is_warn(), "got: {}", r.message);
        assert!(r.message.contains("hook manager"), "got: {}", r.message);
        assert!(
            !r.message.contains("git config core.hooksPath"),
            "must not tell the user to clobber their manager: {}",
            r.message
        );
    }

    /// A repo whose hooks another manager owns in `.husky`, each hook
    /// written by `hook` from its name, with the given mode.
    #[cfg(unix)]
    fn managed_hooks(dir: &Path, hook: impl Fn(&str) -> String, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        git(dir, &["init", "-b", "main"]);
        write_shims(dir);
        let husky = dir.join(".husky");
        std::fs::create_dir_all(&husky).unwrap();
        for entry in std::fs::read_dir(dir.join(".codeflow/git-hooks")).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            let path = husky.join(&name);
            std::fs::write(&path, hook(&name)).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        // The absolute form; the relative form is its own note (TSK-1395).
        git(dir, &["config", "core.hooksPath", husky.to_str().unwrap()]);
    }

    /// TSK-1395: another manager's relative hooks path is a note naming the
    /// invocation classes it misses and the absolute-path step, never a
    /// warning (the manager's install step may write it back).
    #[cfg(unix)]
    #[test]
    fn a_manager_relative_hooks_path_is_a_note_with_the_absolute_step() {
        let dir = tempfile::tempdir().unwrap();
        managed_hooks(
            dir.path(),
            |name| format!("#!/bin/sh\n.codeflow/git-hooks/{name} \"$@\"\n"),
            0o755,
        );
        git(dir.path(), &["config", "core.hooksPath", ".husky"]);
        let r = check_hooks(&hooks_opts(dir.path()));
        let Status::Note(remedy) = &r.status else {
            panic!("{:?} {}", r.status, r.message);
        };
        assert!(r.message.contains("(.husky) is relative"), "{}", r.message);
        assert!(
            r.message.contains("inside the git directory"),
            "{}",
            r.message
        );
        let text = remedy.to_string();
        assert!(text.contains("git config core.hooksPath \""), "{text}");
        assert!(text.contains("/.husky\""), "{text}");
        assert!(
            text.contains("install step may set the relative path again"),
            "{text}"
        );
    }

    /// TSK-147 round 3 F6: a manager hook calls its shim only when git runs
    /// it (the file is executable) and the call is on a live line. The
    /// reviewer's fixtures: hooks that name the shim but are not
    /// executable, and executable hooks whose call is commented out.
    #[cfg(unix)]
    #[test]
    fn a_manager_hook_that_git_skips_or_that_comments_the_call_warns() {
        let live = |name: &str| format!("#!/bin/sh\n.codeflow/git-hooks/{name} \"$@\"\n");
        let commented =
            |name: &str| format!("#!/bin/sh\n# .codeflow/git-hooks/{name} \"$@\"\nexit 0\n");
        let trailing =
            |name: &str| format!("#!/bin/sh\nexit 0 # .codeflow/git-hooks/{name} \"$@\"\n");
        for (label, hook, mode, why) in [
            (
                "not executable",
                &live as &dyn Fn(&str) -> String,
                0o644,
                "not executable",
            ),
            ("commented", &commented, 0o755, "no live call"),
            ("trailing comment", &trailing, 0o755, "no live call"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            managed_hooks(dir.path(), hook, mode);
            let r = check_hooks(&hooks_opts(dir.path()));
            assert!(r.status.is_warn(), "{label}: {}", r.message);
            assert!(r.message.contains(why), "{label}: {}", r.message);
        }
    }

    /// TSK-147 round 4 F6: reading a manager's hook proves only the
    /// negative. An executable hook that names every shim may still never
    /// run it, so it is a note, "wiring not verified", naming the real git
    /// event that confirms it, and never a pass. The reviewer's probes: a
    /// call after `exit`, in a false branch, in an unused function, printed,
    /// passed as data, inside a here-document, a masked failure, and the
    /// straight-line control, which reading cannot tell apart from them.
    #[cfg(unix)]
    #[test]
    fn a_manager_hook_that_names_its_shim_is_a_note_never_a_pass() {
        type Probe<'a> = (&'a str, &'a dyn Fn(&str) -> String);
        let call = |name: &str| format!(".codeflow/git-hooks/{name} \"$@\"");
        let probes: [Probe; 8] = [
            ("after exit", &|n| {
                format!("#!/bin/sh\nexit 0\n{}\n", call(n))
            }),
            ("false branch", &|n| {
                format!("#!/bin/sh\nif false; then\n  {}\nfi\nexit 0\n", call(n))
            }),
            ("unused function", &|n| {
                format!("#!/bin/sh\nunused() {{\n  {}\n}}\nexit 0\n", call(n))
            }),
            ("echo only", &|n| {
                format!("#!/bin/sh\nprintf '%s\\n' '.codeflow/git-hooks/{n}'\nexit 0\n")
            }),
            ("colon data", &|n| {
                format!("#!/bin/sh\n: '.codeflow/git-hooks/{n}'\nexit 0\n")
            }),
            ("here document", &|n| {
                format!(
                    "#!/bin/sh\ncat >/dev/null <<'EOF'\n{}\nEOF\nexit 0\n",
                    call(n)
                )
            }),
            ("masked failure", &|n| {
                format!("#!/bin/sh\n{} || true\n", call(n))
            }),
            ("live control", &|n| format!("#!/bin/sh\n{}\n", call(n))),
        ];
        for (label, hook) in probes {
            let dir = tempfile::tempdir().unwrap();
            managed_hooks(dir.path(), hook, 0o755);
            let r = check_hooks(&hooks_opts(dir.path()));
            let Status::Note(remedy) = &r.status else {
                panic!("{label}: {:?} {}", r.status, r.message);
            };
            assert!(
                r.message.contains("wiring not verified"),
                "{label}: {}",
                r.message
            );
            assert!(r.message.contains(".husky"), "{label}: {}", r.message);
            let text = remedy.to_string();
            assert!(text.contains("git commit --allow-empty"), "{label}: {text}");
            assert!(text.contains("git.commit_format"), "{label}: {text}");
        }
    }

    #[test]
    fn test_check_hooks_no_shims_skips_wiring_probe() {
        // A repo without scaffolded shims has nothing to wire — flag, never
        // guess.
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        let r = check_hooks(&hooks_opts(dir.path()));
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
    }

    #[test]
    fn test_check_hooks_some_failing() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| {
            if name == "codeflow" {
                Ok("/usr/local/bin/codeflow".into())
            } else {
                Err("not found".into())
            }
        });
        opts.exec_command = Some(|_cmd, args| {
            // The contract is current; fail just the git-guard handler.
            if args == ["git-hook", "capabilities"] {
                return Ok("hooks 3".into());
            }
            if args.len() >= 2 && args[1] == "git-guard" {
                Err("unknown subcommand".into())
            } else {
                Ok("ok".into())
            }
        });
        let result = check_hooks(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("not responding"));
        assert!(result.message.contains("hook git-guard"));
    }

    #[test]
    fn test_check_network_pass() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| {
            if name == "host" {
                Ok("/usr/bin/host".into())
            } else {
                Err("not found".into())
            }
        });
        opts.exec_command = Some(|_cmd, _args| Ok("github.com has address".into()));
        let result = check_network(&opts);
        assert_eq!(result.status, Status::Pass);
    }

    #[test]
    fn test_check_network_probe_fails_warns_offline() {
        // `host` present but the probe errs → offline (or unreachable) warning.
        let mut opts = test_opts(); // exec_command returns Err
        opts.look_path = Some(|name| {
            if name == "host" {
                Ok("/usr/bin/host".into())
            } else {
                Err("not found".into())
            }
        });
        let result = check_network(&opts);
        assert!(result.status.is_warn());
        assert!(result.message.contains("offline"));
    }

    #[test]
    fn test_check_network_host_absent_skips_not_offline() {
        // `host` not installed must NOT be reported as offline — it is a skipped
        // probe. test_opts()'s look_path errs for every name, including `host`.
        let opts = test_opts();
        let result = check_network(&opts);
        assert!(result.status.is_warn());
        assert!(result.message.contains("not found"));
        assert!(result.message.contains("skipping"));
        assert!(!result.message.contains("offline"));
    }

    #[test]
    fn test_check_permissions_pass() {
        let dir = crate::fixture_tests::project_dir();
        std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_permissions(&opts);
        assert_eq!(result.status, Status::Pass);
    }

    /// Permission probes create persistent lock files. Their fixtures must
    /// keep those writes out of a repository enclosing TMPDIR (issue 104).
    #[cfg(unix)]
    #[test]
    fn permission_fixtures_leave_the_enclosing_repository_unchanged() {
        let parent = tempfile::tempdir().unwrap();
        git2::Repository::init(parent.path()).unwrap();
        let inside = parent.path().join("tmp");
        std::fs::create_dir(&inside).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let alias = outside.path().join("link");
        std::os::unix::fs::symlink(&inside, &alias).unwrap();
        for temporary in [&inside, &alias] {
            for test in [
                "doctor::tests::test_check_permissions_pass",
                "doctor::tests::r23_dangling_codeflow_dir_fails_permissions",
            ] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", test, "--nocapture"])
                    .env("TMPDIR", temporary)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{test}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(
                    !parent.path().join(".git/codeflow").exists(),
                    "{test} wrote a gate lock outside its fixture through {}",
                    temporary.display()
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_check_permissions_readonly_fails() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join(".codeflow");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().to_string();
        let result = check_permissions(&opts);

        // Restore so tempdir cleanup succeeds.
        std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("not writable"));
    }

    fn in_sandbox(name: &str) -> Option<std::ffi::OsString> {
        (name == "SANDBOX_RUNTIME").then(|| "1".into())
    }

    /// TSK-216 AC-3: the permissions check names each full-gate directory
    /// this process cannot write, and says when it runs in the sandbox.
    #[test]
    fn test_check_permissions_names_unwritable_gate_directories() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".codeflow")).unwrap();
        git2::Repository::init(&project).unwrap();
        let mut opts = test_opts();
        opts.project_dir = project.to_string_lossy().to_string();

        opts.codeflow_home = Some(dir.path().join("home"));
        let result = check_permissions(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
        assert!(result.message.contains("writable"), "{}", result.message);
        assert!(!result.message.contains("sandbox"), "{}", result.message);

        let blocked = dir.path().join("not-a-dir");
        std::fs::write(&blocked, "file").unwrap();
        opts.codeflow_home = Some(blocked.clone());
        opts.env_var = Some(in_sandbox);
        let result = check_permissions(&opts);
        let Status::Warn(remedy) = &result.status else {
            panic!("{:?} {}", result.status, result.message);
        };
        let locks = blocked.join("locks").display().to_string();
        assert!(result.message.contains(&locks), "{}", result.message);
        assert!(remedy.to_string().contains(&locks), "{remedy}");
        // TSK-1044 AC-4: no shipped preset grants the evidence folder, so
        // in the Claude sandbox it is unwritable by design and never asked
        // for in the remedy.
        let evidence = blocked.join("gate-runs").display().to_string();
        assert!(!remedy.to_string().contains(&evidence), "{remedy}");
        assert!(
            result.message.contains(
                "not writable in the Claude Code sandbox: only a full gate copies its record there"
            ),
            "{}",
            result.message
        );
        assert!(result.message.contains(SANDBOX_NOTE), "{}", result.message);
        assert!(remedy.to_string().contains("allowWrite"), "{remedy}");
    }

    /// TSK-337 review fix 5: the most specific covering entry decides, in
    /// `~` or absolute form, and an entry doctor cannot place is unresolved.
    #[test]
    fn codex_grants_resolve_the_most_specific_covering_entry() {
        let entries = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect()
        };
        let home = Path::new("/home/someone");
        let grant = |pairs: &[(&str, &str)], home: Option<&Path>| {
            codex_grant(&entries(pairs), ".codeflow/locks", home)
        };
        assert_eq!(grant(&[], Some(home)), CodexGrant::NotWrite);
        assert_eq!(
            grant(&[("/home/someone", "write")], Some(home)),
            CodexGrant::Write
        );
        assert_eq!(
            grant(
                &[("/home/someone", "write"), ("~/.codeflow", "read")],
                Some(home)
            ),
            CodexGrant::NotWrite
        );
        assert_eq!(
            grant(
                &[("~", "read"), ("/home/someone/.codeflow/locks", "write")],
                Some(home)
            ),
            CodexGrant::Write
        );
        assert_eq!(grant(&[("/", "write")], Some(home)), CodexGrant::Write);
        assert_eq!(
            grant(&[("/home/other", "write")], Some(home)),
            CodexGrant::NotWrite
        );
        assert_eq!(
            grant(&[("/home/someone", "write")], None),
            CodexGrant::Unresolved
        );
        assert_eq!(grant(&[("~/.codeflow", "write")], None), CodexGrant::Write);
        assert_eq!(
            grant(&[(".codeflow", "write")], Some(home)),
            CodexGrant::NotWrite
        );
        assert_eq!(
            grant(&[(":root", "write")], Some(home)),
            CodexGrant::Unresolved
        );
        assert_eq!(
            grant(&[("~/.ssh/**", "deny")], Some(home)),
            CodexGrant::NotWrite
        );
        assert_eq!(
            grant(&[("~/.code*", "write")], Some(home)),
            CodexGrant::Unresolved
        );
        assert_eq!(
            grant(&[("~/.codeflow/locks/*.lock", "deny")], Some(home)),
            CodexGrant::Unresolved
        );
        assert_eq!(
            grant(&[("/etc/**", "read")], Some(home)),
            CodexGrant::NotWrite
        );
    }

    /// TSK-337 AC-6: the permissions check reports the Codex profiles'
    /// grants on the gate's home folders, with and without them, and inside
    /// a Codex sandbox its remedy is the builder relaunch.
    #[test]
    fn test_check_permissions_reports_codex_profile_grants() {
        fn in_codex(name: &str) -> Option<std::ffi::OsString> {
            (name == "CODEX_SANDBOX").then(|| "seatbelt".into())
        }
        fn no_env(_: &str) -> Option<std::ffi::OsString> {
            None
        }
        fn with_home(name: &str) -> Option<std::ffi::OsString> {
            (name == "HOME").then(|| "/home/someone".into())
        }
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".codeflow")).unwrap();
        std::fs::create_dir_all(project.join(".codex")).unwrap();
        git2::Repository::init(&project).unwrap();
        let mut opts = test_opts();
        opts.project_dir = project.to_string_lossy().to_string();
        opts.env_var = Some(with_home);
        opts.codeflow_home = Some(dir.path().join("home"));
        let config = project.join(".codex/config.toml");

        std::fs::write(
            &config,
            include_str!("../../../../assets/base/codex/config.toml"),
        )
        .unwrap();
        let result = check_permissions(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
        assert!(
            result.message.contains("Codex profiles in .codex/config.toml: cf-builder writes ~/.codeflow/locks, does not write ~/.codeflow/gate-runs; cf-guard does not write ~/.codeflow/locks or ~/.codeflow/gate-runs"),
            "{}",
            result.message
        );
        assert!(!result.message.contains("restores"), "{}", result.message);
        assert!(!result.message.contains("unwritable"), "{}", result.message);

        // The table from before TSK-1003, as this repository's main checkout
        // had it on 2026-10-27; inheritance through `extends` counts.
        std::fs::write(
            &config,
            "[permissions.cf-guard]\nextends = \":workspace\"\n[permissions.cf-builder]\nextends = \"cf-guard\"\n[permissions.cf-builder.filesystem.\":workspace_roots\"]\n\".git\" = \"write\"\n",
        )
        .unwrap();
        let result = check_permissions(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
        assert!(
            result
                .message
                .contains("cf-builder does not write ~/.codeflow/locks or ~/.codeflow/gate-runs; cf-guard does not write ~/.codeflow/locks or ~/.codeflow/gate-runs (the shipped cf-builder writes ~/.codeflow/locks"),
            "{}",
            result.message
        );
        std::fs::write(
            &config,
            "[permissions.cf-guard.filesystem]\n\"~/.codeflow/locks\" = \"write\"\n[permissions.cf-builder]\nextends = \"cf-guard\"\n",
        )
        .unwrap();
        let result = check_permissions(&opts);
        assert!(
            result
                .message
                .contains("cf-builder writes ~/.codeflow/locks, does not write ~/.codeflow/gate-runs; cf-guard writes ~/.codeflow/locks, does not write"),
            "{}",
            result.message
        );
        // Fix 5 of the TSK-337 review: a grant on a covering ancestor
        // counts, a more specific entry overrides it, a child's entry
        // replaces its parent's, and an entry doctor cannot resolve is said.
        std::fs::write(
            &config,
            "[permissions.cf-guard.filesystem]\n\"~/.codeflow\" = \"write\"\n\"~/.codeflow/gate-runs\" = \"read\"\n[permissions.cf-builder]\nextends = \"cf-guard\"\n[permissions.cf-builder.filesystem]\n\"~/.codeflow\" = \"read\"\n\"~/.codeflow/locks/\" = \"write\"\n",
        )
        .unwrap();
        let result = check_permissions(&opts);
        assert!(
            result
                .message
                .contains("cf-builder writes ~/.codeflow/locks, does not write ~/.codeflow/gate-runs; cf-guard writes ~/.codeflow/locks, does not write ~/.codeflow/gate-runs"),
            "{}",
            result.message
        );
        std::fs::write(
            &config,
            "[permissions.cf-guard.filesystem]\n\"~\" = \"write\"\n\"~/.ssh/**\" = \"deny\"\n[permissions.cf-builder]\nextends = \"cf-guard\"\n[permissions.cf-builder.filesystem]\n\"~/.codeflow/*\" = \"write\"\n",
        )
        .unwrap();
        let result = check_permissions(&opts);
        assert!(
            result
                .message
                .contains("cf-builder has an entry that may cover ~/.codeflow/locks and ~/.codeflow/gate-runs and that doctor does not resolve; cf-guard writes ~/.codeflow/locks and ~/.codeflow/gate-runs (the shipped cf-builder writes ~/.codeflow/locks"),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .contains("leave ~/.codeflow/gate-runs unwritable"),
            "{}",
            result.message
        );

        std::fs::remove_file(&config).unwrap();
        let result = check_permissions(&opts);
        assert!(!result.message.contains("Codex"), "{}", result.message);

        let blocked = dir.path().join("not-a-dir");
        std::fs::write(&blocked, "file").unwrap();
        opts.codeflow_home = Some(blocked);
        opts.env_var = Some(in_codex);
        let result = check_permissions(&opts);
        let Status::Warn(remedy) = &result.status else {
            panic!("{:?} {}", result.status, result.message);
        };
        let remedy = remedy.to_string();
        assert!(remedy.contains("transport.md"), "{remedy}");
        assert!(remedy.contains("cf-guard"), "{remedy}");
        assert!(!remedy.contains("allowWrite"), "{remedy}");

        // TSK-337 AC-5: in a Codex seat the evidence folder is unwritable by
        // design; the lock folders decide the status.
        let home = dir.path().join("evidence-blocked");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("gate-runs"), "file").unwrap();
        opts.codeflow_home = Some(home.clone());
        let result = check_permissions(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
        assert!(
            result
                .message
                .contains("not writable in a Codex seat: only a full gate copies its record there"),
            "{}",
            result.message
        );
        assert!(
            result.message.contains("lock directories are writable"),
            "{}",
            result.message
        );
        // TSK-1156: the check names what a builder seat can and cannot do,
        // and no longer tells the seat who must run gates.
        assert!(
            result.message.contains(BUILDER_SEAT_LIMITS),
            "{}",
            result.message
        );
        assert!(
            result
                .message
                .contains("cannot: write the shared git config file"),
            "{}",
            result.message
        );
        assert!(!result.message.contains("by design"), "{}", result.message);
        assert!(
            !result.message.contains("stay with the primary"),
            "{}",
            result.message
        );
        opts.env_var = Some(no_env);
        let result = check_permissions(&opts);
        assert!(
            matches!(result.status, Status::Warn(_)),
            "{}",
            result.message
        );
        assert!(
            !result.message.contains("only a full gate copies"),
            "{}",
            result.message
        );
    }

    /// TSK-216 AC-3: in the sandbox the network probe is an HTTPS request,
    /// which its proxy carries, never a direct DNS lookup, and it passes
    /// only on an HTTP 2xx or 3xx answer.
    #[test]
    fn test_check_network_in_the_sandbox_probes_https() {
        let mut opts = test_opts();
        opts.env_var = Some(in_sandbox);
        opts.look_path = Some(|name| Ok(format!("/usr/bin/{name}")));
        opts.exec_command = Some(|cmd, args| {
            if cmd == "curl" && args.contains(&"https://github.com") {
                Ok("200".into())
            } else {
                Err("no direct DNS in the sandbox".into())
            }
        });
        let result = check_network(&opts);
        assert_eq!(result.status, Status::Pass, "{}", result.message);
        assert!(result.message.contains("HTTP 200"), "{}", result.message);
        assert!(result.message.contains(SANDBOX_NOTE), "{}", result.message);

        // A proxy refusal still exits 0 and is not connectivity.
        opts.exec_command = Some(|_, _| Ok("403".into()));
        let result = check_network(&opts);
        assert!(result.status.is_warn(), "{}", result.message);
        assert!(result.message.contains("HTTP 403"), "{}", result.message);
        assert!(!result.message.contains("OK"), "{}", result.message);

        // No response at all.
        opts.exec_command = Some(|_, _| Ok("000".into()));
        let result = check_network(&opts);
        assert!(result.status.is_warn(), "{}", result.message);
        assert!(
            result.message.contains("no HTTP status"),
            "{}",
            result.message
        );

        // A transport failure quotes curl's error.
        opts.exec_command = Some(|_, _| Err("curl: (56) CONNECT tunnel failed\n".into()));
        let result = check_network(&opts);
        assert!(result.status.is_warn());
        assert!(
            result.message.contains("CONNECT tunnel failed"),
            "{}",
            result.message
        );
        assert!(result.message.contains(SANDBOX_NOTE), "{}", result.message);
    }

    /// Delegate prerequisites present, with `codex login status` answering
    /// `login`.
    fn delegates_with_login(
        login: fn(&str, &[&str]) -> Result<String, String>,
        sandbox: bool,
    ) -> CheckResult {
        let mut opts = test_opts();
        if sandbox {
            opts.env_var = Some(in_sandbox);
        } else {
            opts.env_var = Some(|_| None);
        }
        opts.look_path = Some(|name| match name {
            "codex" | "claude" | "herdr" => Ok(format!("/usr/local/bin/{name}")),
            _ => Err("not found".into()),
        });
        opts.exec_command = Some(login);
        check_delegates(&opts)
    }

    fn access_denied(_: &str, args: &[&str]) -> Result<String, String> {
        match args {
            ["login", "status"] => Err("Error: Permission denied (os error 1)\n".into()),
            ["plugin", "list", "--json"] => {
                Ok(r#"[{"id":"codex@openai-codex","enabled":true}]"#.into())
            }
            _ => Ok("ready".into()),
        }
    }

    fn signed_out(_: &str, args: &[&str]) -> Result<String, String> {
        match args {
            ["login", "status"] => Err("Not logged in\n".into()),
            ["plugin", "list", "--json"] => {
                Ok(r#"[{"id":"codex@openai-codex","enabled":true}]"#.into())
            }
            _ => Ok("ready".into()),
        }
    }

    /// TSK-216 AC-3: in the sandbox a failed `codex login status` that does
    /// not say it is signed out leaves the sign-in unconfirmed and quotes the
    /// failure; an explicit "Not logged in" is a sign-in to fix everywhere.
    #[test]
    fn test_check_delegates_in_the_sandbox_reports_auth_unreadable() {
        let result = delegates_with_login(access_denied, true);
        let Status::Note(remedy) = &result.status else {
            panic!("{:?} {}", result.status, result.message);
        };
        assert!(result.message.contains("unconfirmed"), "{}", result.message);
        assert!(
            result.message.contains("Permission denied"),
            "{}",
            result.message
        );
        assert!(
            !result.message.contains("`codex login`"),
            "{}",
            result.message
        );
        assert!(result.message.contains(SANDBOX_NOTE), "{}", result.message);
        assert!(
            remedy.to_string().contains("outside the sandbox"),
            "{remedy}"
        );

        // Signed out, said so: a sign-in to fix, sandbox or not.
        for sandbox in [true, false] {
            let result = delegates_with_login(signed_out, sandbox);
            assert!(
                result.status.is_warn(),
                "{:?} {}",
                result.status,
                result.message
            );
            assert!(
                result.message.contains("`codex login`"),
                "{}",
                result.message
            );
        }

        // Outside the sandbox any failure is a sign-in to fix.
        let result = delegates_with_login(access_denied, false);
        assert!(result.status.is_warn());
        assert!(
            result.message.contains("`codex login`"),
            "{}",
            result.message
        );
    }

    #[test]
    fn test_check_delegates_bidirectional_prerequisites_pass() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| match name {
            "codex" => Ok("/usr/local/bin/codex".into()),
            "claude" => Ok("/usr/local/bin/claude".into()),
            "tmux" => Ok("/usr/local/bin/tmux".into()),
            "herdr" => Ok("/usr/local/bin/herdr".into()),
            _ => Err("not found".into()),
        });
        opts.exec_command = Some(|_, args| {
            if args == ["plugin", "list", "--json"] {
                Ok(r#"[{"id":"codex@openai-codex","enabled":true}]"#.into())
            } else {
                Ok("ready".into())
            }
        });
        let result = check_delegates(&opts);
        assert_eq!(result.status, Status::Pass);
        assert!(
            result.message.contains("bidirectional prerequisites"),
            "got: {}",
            result.message
        );
        assert!(result.message.contains("interactive canaries"));
        assert!(
            result
                .message
                .contains("optional Codex plugin fallback is enabled"),
            "got: {}",
            result.message
        );
        assert!(
            result.message.contains("Grok-hosted"),
            "must not claim Grok-hosted lanes complete: {}",
            result.message
        );
    }

    #[test]
    fn test_check_delegates_all_tools_missing_warns_not_fails() {
        // Optional capability: absence is explicit but never a doctor failure.
        let opts = test_opts();
        let result = check_delegates(&opts);
        assert!(result.status.is_warn());
        assert!(
            result.message.contains("codex missing"),
            "got: {}",
            result.message
        );
        assert!(
            result.message.contains("claude missing"),
            "got: {}",
            result.message
        );
        assert!(
            result.message.contains("herdr and tmux missing"),
            "got: {}",
            result.message
        );
    }

    /// TSK-213: the Codex plugin is an optional fallback (ADR-0077), so a
    /// disabled plugin is never a gap, and a missing Herdr is, with tmux
    /// named as the last fallback.
    #[test]
    fn test_check_delegates_reports_auth_mcp_and_host_gaps_never_the_plugin() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| match name {
            "codex" => Ok("/usr/local/bin/codex".into()),
            "claude" => Ok("/usr/local/bin/claude".into()),
            "tmux" => Ok("/usr/local/bin/tmux".into()),
            _ => Err("not found".into()),
        });
        opts.exec_command = Some(|cmd, args| {
            if cmd.contains("claude") && args == ["plugin", "list", "--json"] {
                Ok(r#"[{"id":"codex@openai-codex","enabled":false}]"#.into())
            } else {
                Err("not ready".into())
            }
        });
        let result = check_delegates(&opts);
        assert!(result.status.is_warn());
        assert!(
            result.message.contains("codex login"),
            "got: {}",
            result.message
        );
        assert!(
            result.message.contains("Codex MCP"),
            "got: {}",
            result.message
        );
        assert!(
            result.message.contains("Claude MCP"),
            "got: {}",
            result.message
        );
        assert!(
            !result.message.contains("plugin"),
            "a disabled plugin is not a gap: {}",
            result.message
        );
        assert!(
            result
                .message
                .contains("herdr missing from PATH (seats fall back to tmux)"),
            "got: {}",
            result.message
        );
        assert!(
            result.message.contains("interactive TTY"),
            "got: {}",
            result.message
        );
    }

    /// TSK-147 round 3 F5: a gap this machine closes gets the local
    /// remedy; only a sign-in, alone, gets the operator's account remedy.
    #[test]
    fn delegate_gaps_split_local_repair_from_the_sign_in() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| match name {
            "codex" => Ok("/usr/local/bin/codex".into()),
            "claude" => Ok("/usr/local/bin/claude".into()),
            "tmux" => Ok("/usr/local/bin/tmux".into()),
            "herdr" => Ok("/usr/local/bin/herdr".into()),
            _ => Err("not found".into()),
        });
        opts.exec_command = Some(|_, args| match args {
            ["login", "status"] => Err("signed out".into()),
            ["plugin", "list", "--json"] => {
                Ok(r#"[{"id":"codex@openai-codex","enabled":true}]"#.into())
            }
            _ => Ok("ready".into()),
        });
        let result = check_delegates(&opts);
        assert_eq!(
            result.status,
            Status::Warn(remedy::DOCTOR_DELEGATES_SIGN_IN.remedy()),
            "{}",
            result.message
        );
        assert!(result.message.contains("codex login"), "{}", result.message);

        let mut opts = test_opts();
        opts.look_path = Some(|name| match name {
            "codex" => Ok("/usr/local/bin/codex".into()),
            "claude" => Ok("/usr/local/bin/claude".into()),
            _ => Err("not found".into()),
        });
        opts.exec_command = Some(|_, args| match args {
            ["login", "status"] => Err("signed out".into()),
            ["plugin", "list", "--json"] => {
                Ok(r#"[{"id":"codex@openai-codex","enabled":true}]"#.into())
            }
            _ => Ok("ready".into()),
        });
        let result = check_delegates(&opts);
        assert_eq!(
            result.status,
            Status::Warn(remedy::DOCTOR_DELEGATES.remedy()),
            "{}",
            result.message
        );
        assert!(
            result.message.contains("tmux missing"),
            "{}",
            result.message
        );
    }

    #[test]
    fn test_codex_plugin_enabled_requires_exact_enabled_plugin() {
        assert!(codex_plugin_enabled(r#"[{"id":"codex@openai-codex","enabled":true}]"#).unwrap());
        assert!(!codex_plugin_enabled(r#"[{"id":"codex@openai-codex","enabled":false}]"#).unwrap());
        assert!(!codex_plugin_enabled(r#"[{"id":"other","enabled":true}]"#).unwrap());
        assert!(codex_plugin_enabled("not-json").is_err());
    }

    #[test]
    fn test_check_delegates_agy_presence_is_informational() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| match name {
            "codex" => Ok("/usr/local/bin/codex".into()),
            "claude" => Ok("/usr/local/bin/claude".into()),
            "tmux" => Ok("/usr/local/bin/tmux".into()),
            "herdr" => Ok("/usr/local/bin/herdr".into()),
            "agy" => Ok("/usr/local/bin/agy".into()),
            _ => Err("not found".into()),
        });
        opts.exec_command = Some(|_, args| {
            if args == ["plugin", "list", "--json"] {
                Ok(r#"[{"id":"codex@openai-codex","enabled":true}]"#.into())
            } else {
                Ok("ready".into())
            }
        });
        let result = check_delegates(&opts);
        assert_eq!(result.status, Status::Pass);
        assert!(
            result.message.contains("agy present"),
            "got: {}",
            result.message
        );
    }

    #[test]
    fn test_delegate_roundtrip_passes_all_binary_steps() {
        let mut opts = test_opts();
        opts.look_path = Some(|name| {
            (name == "codeflow")
                .then(|| "/usr/local/bin/codeflow".to_string())
                .ok_or_else(|| "not found".to_string())
        });
        opts.exec_command_stdin = Some(|_, _, _| Ok(String::new()));
        let result = check_delegate_roundtrip(&opts);
        assert_eq!(result.status, Status::Pass);
        assert!(result.message.contains("round trip passed"));
    }

    #[test]
    fn test_delegate_roundtrip_is_fail_severity() {
        let mut opts = test_opts();
        opts.look_path = Some(|_| Ok("/usr/local/bin/codeflow".to_string()));
        opts.exec_command_stdin = Some(|_, args, _| {
            if args.contains(&"arm") {
                Err("synthetic arm failure".to_string())
            } else {
                Ok(String::new())
            }
        });
        let result = check_delegate_roundtrip(&opts);
        assert_eq!(result.status, Status::Fail);
        assert!(result.message.contains("failed at arm"));
    }

    #[cfg(unix)]
    #[test]
    fn test_delegate_roundtrip_workspace_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("roundtrip");
        create_private_roundtrip_root(&root).unwrap();
        assert_eq!(
            std::fs::metadata(root).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn test_repo_integrity_bare_with_working_tree_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        opts.exec_command = Some(|_, args| {
            if args.contains(&"--is-bare-repository") {
                Ok("true\n".into())
            } else {
                Ok(String::new())
            }
        });
        let r = check_repo_integrity(&opts);
        assert_eq!(r.status, Status::Fail);
        assert!(r.message.contains("core.bare"), "got: {}", r.message);
        assert!(
            r.message.contains("git config core.bare false"),
            "remedy: {}",
            r.message
        );
    }

    #[test]
    fn test_repo_integrity_protected_in_linked_worktree_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        opts.exec_command = Some(|_, args| {
            if args.contains(&"--is-bare-repository") {
                Ok("false\n".into())
            } else if args.contains(&"worktree") {
                // Root on a feature branch; a LINKED worktree holds main.
                Ok("worktree /repo/root\nHEAD aaa\nbranch refs/heads/feat/x\n\nworktree /repo/wt\nHEAD bbb\nbranch refs/heads/main\n".into())
            } else {
                Ok(String::new())
            }
        });
        let r = check_repo_integrity(&opts);
        assert_eq!(r.status, Status::Fail);
        assert!(r.message.contains("main"), "got: {}", r.message);
        assert!(r.message.contains("worktree"), "got: {}", r.message);
    }

    #[test]
    fn test_repo_integrity_healthy_passes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        opts.exec_command = Some(|_, args| {
            if args.contains(&"--is-bare-repository") {
                Ok("false\n".into())
            } else if args.contains(&"worktree") {
                // Root holds main (allowed); the linked worktree is a feature.
                Ok("worktree /repo/root\nHEAD aaa\nbranch refs/heads/main\n\nworktree /repo/wt\nHEAD bbb\nbranch refs/heads/feat/x\n".into())
            } else {
                Ok(String::new())
            }
        });
        let r = check_repo_integrity(&opts);
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
    }

    #[test]
    fn test_repo_integrity_unreadable_state_refuses() {
        // Unavailable Git evidence cannot certify repository integrity.
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts(); // exec_command returns Err
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_repo_integrity(&opts);
        assert_eq!(r.status, Status::Fail);
        assert!(r.message.contains("cannot read repository bare state"));
    }

    /// A link to nothing at `path`, with its parent created.
    #[cfg(unix)]
    fn dangling(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("gone", path).unwrap();
    }

    #[cfg(unix)]
    fn opts_at(dir: &Path) -> Options {
        Options {
            project_dir: dir.to_string_lossy().into_owned(),
            ..test_opts()
        }
    }

    /// A dangling link where doctor reads an input is an input that cannot
    /// be read, never a missing one: each check fails instead of passing
    /// as not applicable. Missing inputs keep their passing results.
    #[cfg(unix)]
    #[test]
    fn r23_dangling_customization_docs_fail() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            check_customization(&opts_at(dir.path())).status,
            Status::Pass
        );
        dangling(&dir.path().join("docs").join("product.md"));
        let result = check_customization(&opts_at(dir.path()));
        assert_eq!(result.status, Status::Fail, "{}", result.message);
    }

    #[cfg(unix)]
    #[test]
    fn r23_dangling_codeflow_dir_fails_permissions() {
        let dir = crate::fixture_tests::project_dir();
        assert_eq!(check_permissions(&opts_at(dir.path())).status, Status::Pass);
        dangling(&dir.path().join(".codeflow"));
        let result = check_permissions(&opts_at(dir.path()));
        assert_eq!(result.status, Status::Fail, "{}", result.message);
    }

    #[cfg(unix)]
    #[test]
    fn r23_dangling_git_entry_is_not_a_missing_working_tree() {
        let bare = |dir: &Path| {
            let mut opts = opts_at(dir);
            opts.exec_command = Some(|_, args| {
                if args.contains(&"--is-bare-repository") {
                    Ok("true\n".into())
                } else {
                    Ok(String::new())
                }
            });
            check_repo_integrity(&opts)
        };
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(bare(dir.path()).status, Status::Pass);
        dangling(&dir.path().join(".git"));
        let result = bare(dir.path());
        assert_eq!(result.status, Status::Fail, "{}", result.message);
    }

    #[cfg(unix)]
    #[test]
    fn r23_dangling_ci_file_fails_the_perimeter() {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let before = check_ci_perimeter(&opts_at(dir.path()));
        assert_ne!(before.status, Status::Fail, "{}", before.message);
        dangling(&dir.path().join(".gitlab-ci.yml"));
        let result = check_ci_perimeter(&opts_at(dir.path()));
        assert_eq!(result.status, Status::Fail, "{}", result.message);
        assert!(
            result.message.contains(".gitlab-ci.yml"),
            "{}",
            result.message
        );
    }

    #[cfg(unix)]
    #[test]
    fn r23_dangling_instruction_file_fails_the_budget() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            check_instructions(&opts_at(dir.path())).status,
            Status::Pass
        );
        dangling(&dir.path().join("AGENTS.md"));
        let result = check_instructions(&opts_at(dir.path()));
        assert_eq!(result.status, Status::Fail, "{}", result.message);
    }

    #[cfg(unix)]
    #[test]
    fn r23_dangling_kernel_or_skill_tree_fails_reading() {
        let dir = tempfile::tempdir().unwrap();
        let control = check_reading(&opts_at(dir.path()));
        assert_ne!(control.status, Status::Fail, "{}", control.message);
        dangling(&dir.path().join("AGENTS.md"));
        let result = check_reading(&opts_at(dir.path()));
        assert_eq!(result.status, Status::Fail, "{}", result.message);

        let dir = tempfile::tempdir().unwrap();
        dangling(&dir.path().join(".claude").join("skills"));
        let result = check_reading(&opts_at(dir.path()));
        assert_eq!(result.status, Status::Fail, "{}", result.message);
    }

    #[cfg(unix)]
    #[test]
    fn r23_dangling_pin_input_fails_the_ci_pin() {
        let dir = tempfile::tempdir().unwrap();
        let control = ci_pin::report(dir.path());
        assert_ne!(control.status, Status::Fail, "{}", control.message);
        dangling(&dir.path().join(".codeflow").join("project.toml"));
        let result = ci_pin::report(dir.path());
        assert_eq!(result.status, Status::Fail, "{}", result.message);
    }

    // --- ci-perimeter -------------------------------------------------------

    /// The shipped CI templates, as a project copies them.
    const SHIPPED_GITHUB_CI: &str = include_str!("../../../../assets/base/ci/codeflow-ci.yml");
    const SHIPPED_GITHUB_POLICY: &str =
        include_str!("../../../../assets/base/ci/codeflow-policy.yml");
    const SHIPPED_GITLAB: &str = include_str!("../../../../assets/base/ci/.gitlab-ci.yml");
    const SHIPPED_BITBUCKET: &str =
        include_str!("../../../../assets/base/ci/bitbucket-pipelines.yml");
    const SHIPPED_GENERIC: &str = include_str!("../../../../assets/base/ci/ci-generic.sh");

    fn write_ci(root: &Path, body: &str) {
        let ci = root.join(CI_DEFAULT_DEST);
        std::fs::create_dir_all(ci.parent().unwrap()).unwrap();
        std::fs::write(&ci, body).unwrap();
    }

    /// A project pinning `1.2.3` whose CI file at `dest` holds `body`.
    fn perimeter(dest: &str, body: &str) -> CheckResult {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let path = dir.path().join(dest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            dir.path().join(".codeflow/project.toml"),
            "scaffold_version = \"1.2.3\"\n",
        )
        .unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        check_ci_perimeter(&opts)
    }

    /// The report for a CI file doctor cannot verify: no pin, version or
    /// checksum claim, and it says so (TSK-182).
    fn assert_unverified(r: &CheckResult) {
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
        assert!(r.message.contains("cannot verify"), "got: {}", r.message);
        for claim in ["CI installs", "pins", "1.2.3", "verified against"] {
            assert!(!r.message.contains(claim), "{claim}: {}", r.message);
        }
    }

    /// `text` with the first line holding `from` replaced by `to`.
    fn edit_line(text: &str, from: &str, to: &str) -> String {
        let at = text.find(from).expect("the shipped line");
        format!("{}{to}{}", &text[..at], &text[at + from.len()..])
    }

    #[test]
    fn test_ci_perimeter_placeholder_warns() {
        let dir = tempfile::tempdir().unwrap();
        write_ci(
            dir.path(),
            "steps:\n  - name: Install codeflow\n    run: echo \"::error::codeflow install step is an unwired PLACEHOLDER\"\n",
        );
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_ci_perimeter(&opts);
        assert!(r.status.is_warn());
        assert!(r.message.contains("not armed"), "got: {}", r.message);
        assert!(
            r.message.contains("codeflow-ci.yml"),
            "names the file: {}",
            r.message
        );
    }

    #[test]
    fn test_ci_perimeter_wired_passes() {
        let r = perimeter(CI_DEFAULT_DEST, SHIPPED_GITHUB_CI);
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
        // The target-side pin, not the old placeholder story (TSK-095).
        assert!(
            r.message
                .contains("the codeflow version the target branch pins (1.2.3 here)"),
            "got: {}",
            r.message
        );
        assert!(r.message.contains("sha256.sum"), "got: {}", r.message);
        // sathyassn/codeflow#46: the setup hook's state rides along.
        assert!(
            r.message
                .ends_with("; no project setup hook (.codeflow/ci-setup.sh)"),
            "got: {}",
            r.message
        );
    }

    /// TSK-182 AC-4: every shipped template, as copied, keeps the TSK-095
    /// pin report.
    #[test]
    fn test_ci_perimeter_recognizes_every_shipped_template() {
        for (dest, body) in [
            (CI_DEFAULT_DEST, SHIPPED_GITHUB_CI),
            (CI_DEFAULT_DEST, SHIPPED_GITHUB_POLICY),
            (".gitlab-ci.yml", SHIPPED_GITLAB),
            ("bitbucket-pipelines.yml", SHIPPED_BITBUCKET),
            (".gitlab-ci.yml", SHIPPED_GENERIC),
        ] {
            let r = perimeter(dest, body);
            assert_eq!(r.status, Status::Pass, "{dest}: {}", r.message);
            assert!(
                r.message
                    .contains("the codeflow version the target branch pins (1.2.3 here)"),
                "{dest}: {}",
                r.message
            );
        }
    }

    /// Issue 148: the shipped policy workflow pins its checkout by commit. A
    /// copy that still has the `v6` tag that 3.1.0 shipped, or a commit an
    /// adopter pinned itself, is the same install; any other ref is an edit.
    #[test]
    fn test_ci_perimeter_recognizes_the_policy_workflow_under_either_checkout_pin() {
        const SHIPPED_STEP: &str =
            "- uses: actions/checkout@d23441a48e516b6c34aea4fa41551a30e30af803 # v6.1.0";
        assert!(SHIPPED_GITHUB_POLICY.contains(SHIPPED_STEP));
        for step in [
            "- uses: actions/checkout@v6",
            "- uses: actions/checkout@0123456789abcdef0123456789abcdef01234567",
            "- uses: actions/checkout@0123456789abcdef0123456789abcdef01234567 # v6.0.0",
        ] {
            let r = perimeter(
                CI_DEFAULT_DEST,
                &edit_line(SHIPPED_GITHUB_POLICY, SHIPPED_STEP, step),
            );
            assert_eq!(r.status, Status::Pass, "{step}: {}", r.message);
            assert!(
                r.message
                    .contains("the codeflow version the target branch pins (1.2.3 here)"),
                "{step}: {}",
                r.message
            );
        }
        for step in [
            "- uses: actions/checkout@main",
            "- uses: actions/checkout@v6.1.0",
            "- uses: actions/checkout@0123456789abcdef",
            "- uses: actions/checkout@v6x",
        ] {
            let r = perimeter(
                CI_DEFAULT_DEST,
                &edit_line(SHIPPED_GITHUB_POLICY, SHIPPED_STEP, step),
            );
            assert_unverified(&r);
        }
    }

    #[test]
    fn test_ci_perimeter_warns_when_nothing_is_pinned() {
        let dir = tempfile::tempdir().unwrap();
        write_ci(dir.path(), SHIPPED_GITHUB_CI);
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_ci_perimeter(&opts);
        assert!(r.status.is_warn(), "got: {}", r.message);
        assert!(
            r.message.contains("no scaffold_version is pinned"),
            "got: {}",
            r.message
        );
    }

    #[test]
    fn test_ci_perimeter_finds_a_copied_in_platform_file() {
        let r = perimeter("bitbucket-pipelines.yml", SHIPPED_BITBUCKET);
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
        assert!(
            r.message.starts_with("bitbucket-pipelines.yml"),
            "got: {}",
            r.message
        );
    }

    #[test]
    fn test_ci_perimeter_does_not_claim_the_pin_for_an_own_install() {
        let r = perimeter(
            CI_DEFAULT_DEST,
            "steps:\n  - name: Build codeflow from source\n    run: cargo install --path crates/codeflow-cli\n",
        );
        assert_unverified(&r);
    }

    /// TSK-182 AC-1: the TSK-095 review probe's workflow, which names
    /// `scaffold_version` only in a comment and installs nothing.
    #[test]
    fn test_ci_perimeter_does_not_claim_the_pin_from_a_comment() {
        let r = perimeter(
            CI_DEFAULT_DEST,
            "# scaffold_version is not used here\nname: external\non: push\njobs:\n  check:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo no codeflow installed\n",
        );
        assert_unverified(&r);
    }

    /// TSK-182 AC-2: the review probe's workflow, which reads the pin from
    /// the head's own state, and the shipped install pointed at the head.
    #[test]
    fn test_ci_perimeter_does_not_claim_the_pin_for_a_head_read() {
        let r = perimeter(
            CI_DEFAULT_DEST,
            "name: custom\non: push\njobs:\n  check:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          version=$(sed -n /scaffold_version/p .codeflow/project.toml)\n          echo \"$version\"\n",
        );
        assert_unverified(&r);
        let head = edit_line(
            SHIPPED_GITHUB_CI,
            "PIN_REF: ${{ github.event.pull_request.base.sha || github.sha }}",
            "PIN_REF: ${{ github.event.pull_request.head.sha || github.sha }}",
        );
        assert_unverified(&perimeter(CI_DEFAULT_DEST, &head));
        let head = edit_line(
            SHIPPED_GITLAB,
            "BASE=\"${CI_MERGE_REQUEST_TARGET_BRANCH_SHA:-}\"",
            "BASE=\"$CI_COMMIT_SHA\"",
        );
        assert_unverified(&perimeter(".gitlab-ci.yml", &head));
    }

    /// TSK-182 AC-3: a pinned install whose checksum comparison is removed.
    #[test]
    fn test_ci_perimeter_does_not_claim_an_unchecked_install() {
        let check = "          if [ \"$actual\" != \"$expected\" ]; then\n            echo \"::error::checksum mismatch for ${asset} (codeflow ${version}): expected ${expected}, got ${actual}; refusing it\"; exit 1\n          fi\n";
        assert!(SHIPPED_GITHUB_CI.contains(check));
        let unchecked = SHIPPED_GITHUB_CI.replace(check, "");
        assert_unverified(&perimeter(CI_DEFAULT_DEST, &unchecked));
    }

    /// TSK-182 AC-5: one edited line of the shared pinned run, or of the
    /// GitHub install, leaves the file unrecognized.
    #[test]
    fn test_ci_perimeter_does_not_claim_an_edited_template() {
        let edited = edit_line(
            SHIPPED_BITBUCKET,
            "codeflow_fail() { echo \"codeflow: error: $*\" >&2; exit 1; }",
            "codeflow_fail() { echo \"codeflow: error: $*\" >&2; }",
        );
        assert_unverified(&perimeter("bitbucket-pipelines.yml", &edited));
        let edited = edit_line(
            SHIPPED_GITHUB_CI,
            "triple=x86_64-unknown-linux-gnu",
            "triple=x86_64-unknown-linux-musl",
        );
        assert_unverified(&perimeter(CI_DEFAULT_DEST, &edited));
        // sathyassn/codeflow#47: an install that no longer compares the
        // pinned digest is not the shipped one either.
        let check = "          if [ -n \"$digest\" ] && [ \"$actual\" != \"$digest\" ]; then\n";
        assert!(SHIPPED_GITHUB_CI.contains(check));
        let unpinned = SHIPPED_GITHUB_CI.replace(check, "          if false; then\n");
        assert_unverified(&perimeter(CI_DEFAULT_DEST, &unpinned));
        let shared = "  [ -z \"$digest\" ] || [ \"$actual\" = \"$digest\" ] ||\n";
        assert!(SHIPPED_GENERIC.contains(shared));
        let unpinned = SHIPPED_GENERIC.replace(shared, "  true ||\n");
        assert_unverified(&perimeter(".gitlab-ci.yml", &unpinned));
    }

    #[test]
    fn test_ci_perimeter_warns_on_an_old_copy_in_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".gitlab-ci.yml"),
            "    # PLACEHOLDER: install the codeflow binary onto PATH, e.g.\n",
        )
        .unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_ci_perimeter(&opts);
        assert!(r.status.is_warn(), "got: {}", r.message);
        assert!(r.message.contains("not armed"), "got: {}", r.message);
    }

    #[test]
    fn test_ci_perimeter_missing_file_skips_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_ci_perimeter(&opts);
        assert_eq!(r.status, Status::Pass);
        assert!(
            r.message.contains("no codeflow CI workflow"),
            "got: {}",
            r.message
        );
    }

    // --- managed-drift ------------------------------------------------------

    /// A single managed-region record whose sha256 is the hash of `block`,
    /// exactly as `codeflow update` records it.
    fn record_region(root: &Path, dest: &str, src: &str, sha_of: &str) {
        use crate::scaffold::state::InstalledFile;
        let mut m = InstalledManifest::new("2.0.0");
        m.files.insert(
            dest.to_string(),
            InstalledFile {
                src: src.to_string(),
                ownership: Ownership::ManagedRegion,
                sha256: sha256_hex(sha_of.as_bytes()),
                exec: false,
            },
        );
        m.store(root).unwrap();
    }

    const REGION_BLOCK: &str =
        "<!-- codeflow:managed:begin scaffold=2.0.0 -->\nrules\n<!-- codeflow:managed:end -->";

    #[test]
    fn test_managed_drift_clean_when_block_matches_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("AGENTS.md"),
            format!("# Mine\n\n{REGION_BLOCK}\n\ntail\n"),
        )
        .unwrap();
        record_region(root, "AGENTS.md", "AGENTS.md.tmpl", REGION_BLOCK);

        let mut opts = test_opts();
        opts.project_dir = root.to_string_lossy().into_owned();
        let r = check_managed_drift(&opts);
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
    }

    #[test]
    fn test_managed_drift_flags_in_marker_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // On disk the region has been hand-edited INSIDE the markers.
        let edited =
            "<!-- codeflow:managed:begin scaffold=2.0.0 -->\nrules HAND EDITED\n<!-- codeflow:managed:end -->";
        std::fs::write(root.join("AGENTS.md"), format!("# Mine\n\n{edited}\n")).unwrap();
        // The record still holds the pristine block's hash.
        record_region(root, "AGENTS.md", "AGENTS.md.tmpl", REGION_BLOCK);

        let mut opts = test_opts();
        opts.project_dir = root.to_string_lossy().into_owned();
        let r = check_managed_drift(&opts);
        assert!(r.status.is_warn());
        assert!(
            r.message.contains("AGENTS.md"),
            "names the drifted file: {}",
            r.message
        );
        assert!(
            r.message.contains("codeflow update"),
            "explains the risk: {}",
            r.message
        );
    }

    #[test]
    fn test_managed_drift_ignores_outside_marker_edits_and_json_regions() {
        use crate::scaffold::state::InstalledFile;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Edits OUTSIDE the markers are project-owned and must NOT flag.
        std::fs::write(
            root.join("AGENTS.md"),
            format!("# Heavily customized intro\n\n{REGION_BLOCK}\n\nlots of my own notes\n"),
        )
        .unwrap();
        // A JSON managed-region (settings): no text markers, and its recorded
        // hash is the shipped preset, never the on-disk block — must be skipped
        // even though the sha deliberately does not match.
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(root.join(".claude/settings.json"), "{\"hooks\": {}}\n").unwrap();

        let mut m = InstalledManifest::new("2.0.0");
        m.files.insert(
            "AGENTS.md".into(),
            InstalledFile {
                src: "AGENTS.md.tmpl".into(),
                ownership: Ownership::ManagedRegion,
                sha256: sha256_hex(REGION_BLOCK.as_bytes()),
                exec: false,
            },
        );
        m.files.insert(
            ".claude/settings.json".into(),
            InstalledFile {
                src: "settings/default.json".into(),
                ownership: Ownership::ManagedRegion,
                sha256: "deadbeef".into(),
                exec: false,
            },
        );
        m.store(root).unwrap();

        let mut opts = test_opts();
        opts.project_dir = root.to_string_lossy().into_owned();
        let r = check_managed_drift(&opts);
        assert_eq!(
            r.status,
            Status::Pass,
            "outside-marker/JSON must not flag: {}",
            r.message
        );
    }

    #[test]
    fn test_managed_drift_no_manifest_passes_quietly() {
        // No installed manifest → nothing to compare → pass, never guess.
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_managed_drift(&opts);
        assert_eq!(r.status, Status::Pass);
    }

    // --- test-config --------------------------------------------------------

    fn write_test_config(root: &Path, body: &str) {
        let cf = root.join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(cf.join("test-config.json"), body).unwrap();
    }

    #[test]
    fn test_check_test_config_absent_passes_quietly() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_test_config(&opts);
        assert_eq!(r.status, Status::Pass);
        assert!(
            r.message.contains("no .codeflow/test-config.json"),
            "got: {}",
            r.message
        );
    }

    #[test]
    fn test_check_test_config_present_healthy_passes() {
        let dir = tempfile::tempdir().unwrap();
        write_test_config(dir.path(), r#"{"schema_version":"1.0","targets":[]}"#);
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_test_config(&opts);
        assert_eq!(r.status, Status::Pass, "got: {}", r.message);
        assert!(r.message.contains("healthy"), "got: {}", r.message);
    }

    #[test]
    fn test_check_test_config_present_unhealthy_warns() {
        let dir = tempfile::tempdir().unwrap();
        // Loadable config, but the target's cwd does not exist → cwd-exists FAIL.
        // `custom` runner emits no probe, so the check stays hermetic.
        write_test_config(
            dir.path(),
            r#"{"schema_version":"1.0","targets":[{"name":"t","runner":"custom","cwd":"nope","modes":{"full":{"command":"echo hi"}}}]}"#,
        );
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let r = check_test_config(&opts);
        assert!(r.status.is_warn(), "got: {}", r.message);
        assert!(r.message.contains("failed"), "got: {}", r.message);
        assert!(
            r.message.contains("codeflow doctor --check test-config"),
            "points to detail: {}",
            r.message
        );
    }

    /// TSK-1014 AC-5: a full command that runs a coverage producer the host
    /// lacks gets one doctor line naming the tool and how to install it. The
    /// `custom` runner emits no probe and the package is absent from the
    /// fresh folder, so the check stays hermetic.
    #[test]
    fn test_check_test_config_names_a_missing_coverage_producer() {
        let dir = tempfile::tempdir().unwrap();
        write_test_config(
            dir.path(),
            r#"{"schema_version":"1.0","targets":[{"name":"web","runner":"custom","cwd":".",
                "modes":{"full":{"command":"./node_modules/.bin/vitest run --coverage.enabled --coverage.provider=v8 --coverage.reporter=lcov"}},
                "coverage":{"format":"lcov","path":"coverage/lcov.info"}}]}"#,
        );
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let result = check_test_config(&opts);
        assert!(result.status.is_warn(), "got: {}", result.message);
        assert!(
            !result.message.contains('\n'),
            "one line: {}",
            result.message
        );
        assert!(
            result
                .message
                .contains("web needs coverage producer @vitest/coverage-v8"),
            "got: {}",
            result.message
        );
        assert!(
            result
                .message
                .contains("npm install --save-dev @vitest/coverage-v8"),
            "got: {}",
            result.message
        );
    }

    #[test]
    fn test_check_test_config_structural_block_warns_as_unenforced() {
        let dir = tempfile::tempdir().unwrap();
        write_test_config(
            dir.path(),
            r#"{"schema_version":"1.0","targets":[{"name":"t","runner":"custom","modes":{"full":{"command":"true"}},"structural":{"source_glob":["src/**/*.rs"]}}]}"#,
        );
        let mut opts = test_opts();
        opts.project_dir = dir.path().to_string_lossy().into_owned();
        let result = check_test_config(&opts);
        assert!(result.status.is_warn(), "got: {}", result.message);
        assert!(result.message.contains("structural-unenforced"));
    }

    #[test]
    fn test_status_serde() {
        let json = serde_json::to_string(&Status::Pass).unwrap();
        assert_eq!(json, "\"pass\"");
        // A warning serializes with the step that clears it (R-80).
        let warn = Status::Warn(crate::remedy::DOCTOR_INIT.remedy());
        let json = serde_json::to_string(&warn).unwrap();
        assert_eq!(
            json,
            "{\"warn\":\"run `codeflow init` in the project root\"}"
        );
    }

    #[test]
    fn test_check_result_serialization() {
        let result = CheckResult {
            name: "test".into(),
            status: Status::Pass,
            message: "ok".into(),
            duration: Duration::from_millis(42),
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"duration\":42"));
    }

    #[tokio::test]
    async fn test_run_all_returns_all_results() {
        let opts = test_opts();
        let results = run_all(&opts).await;
        assert_eq!(results.len(), CHECK_NAMES.len());
    }

    #[test]
    fn test_run_check_valid_name() {
        let opts = test_opts();
        let result = run_check("claude", &opts).unwrap();
        assert_eq!(result.name, "claude");
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_larger_than_a_pipe_does_not_block_a_large_stdin() {
        // `cat` echoes its stdin as it reads, so a writer that sent all of
        // stdin before it read stdout would block with the pipes full.
        let input = "x".repeat(2 * 1024 * 1024);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let captured = run_captured("cat", &[], Duration::from_secs(30), Some(&input), None);
            let exec = Options::default().do_exec_stdin("cat", &[], &input);
            let _ = sender.send((captured, exec));
        });
        let (captured, exec) = receiver
            .recv_timeout(Duration::from_secs(90))
            .expect("the child exchange finished instead of deadlocking on a pipe");
        let captured = captured.unwrap();
        assert_eq!(captured.code, Some(0));
        assert!(captured.stdout.starts_with('x'));
        assert_eq!(exec.unwrap().len(), 2 * 1024 * 1024);
    }

    #[cfg(unix)]
    #[test]
    fn a_descendant_that_keeps_stdin_open_and_never_reads_times_out() {
        // The child exits at once; its background `sleep` keeps only the
        // stdin pipe open, so a 4 MiB write would stay blocked forever. The
        // shell copies stdin to fd 3 first, which every child inherits. Some
        // shells (dash, Linux's /bin/sh) give a background job /dev/null as
        // stdin even with an explicit `<&0`, so fd 0 cannot carry the pipe
        // on every platform.
        let input = "x".repeat(4 * 1024 * 1024);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = Instant::now();
            let run = run_captured(
                "sh",
                &["-c", "exec 3<&0; sleep 30 >/dev/null 2>&1 & exit 0"],
                Duration::from_millis(500),
                Some(&input),
                None,
            );
            let _ = sender.send((run, started.elapsed()));
        });
        let (run, elapsed) = receiver
            .recv_timeout(Duration::from_secs(30))
            .expect("run_captured returned instead of waiting on the blocked write");
        assert!(run.unwrap_err().contains("timed out"));
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }

    /// TSK-327: a run that times out on its blocked write reaps the child
    /// it killed. The child records its pid, exits, and leaves a descendant
    /// holding stdin unread; once the run returns, the child is no longer
    /// waitable. Before, this return killed the group but never reaped the
    /// child, so it stayed a zombie of this process. The reader-error
    /// returns take the same reap; no child can make a pipe read fail, so
    /// they have no test of their own.
    #[cfg(unix)]
    #[test]
    fn a_write_timeout_reaps_the_child_it_killed() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("child");
        let script = format!(
            "echo $$ > '{}'; exec 3<&0; sleep 30 >/dev/null 2>&1 & exit 0",
            pidfile.display()
        );
        let input = "x".repeat(4 * 1024 * 1024);
        let run = run_captured(
            "sh",
            &["-c", &script],
            Duration::from_millis(500),
            Some(&input),
            None,
        );
        assert!(run.unwrap_err().contains("timed out"));
        let child: libc::pid_t = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: `WNOHANG` never blocks; a reaped child is not ours to wait
        // for, so the call fails with ECHILD, while a zombie returns its pid.
        let waited = unsafe { libc::waitpid(child, std::ptr::null_mut(), libc::WNOHANG) };
        let error = std::io::Error::last_os_error();
        assert_eq!(waited, -1, "the child {child} was left unreaped");
        assert_eq!(error.raw_os_error(), Some(libc::ECHILD));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_exits_without_reading_ends_the_write_and_returns_its_status() {
        // Nothing else holds the pipe, so the write ends with a broken pipe
        // and the exit status is the result, not a timeout.
        let input = "x".repeat(4 * 1024 * 1024);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let run = run_captured(
                "sh",
                &["-c", "exit 3"],
                Duration::from_secs(30),
                Some(&input),
                None,
            );
            let _ = sender.send(run);
        });
        let run = receiver
            .recv_timeout(Duration::from_secs(60))
            .expect("run_captured returned instead of waiting on the write");
        assert_eq!(run.unwrap().code, Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn a_writer_that_cannot_start_ends_the_run_with_an_error() {
        let fail = &crate::git::stdin::tests::FAIL_WRITER_START;
        fail.with(|flag| flag.set(true));
        let run = run_captured(
            "sleep",
            &["30"],
            Duration::from_secs(30),
            Some("input"),
            None,
        );
        fail.with(|flag| flag.set(false));
        assert!(run.unwrap_err().contains("injected"));
    }
}

#[cfg(test)]
mod r15_text_regressions {
    #[test]
    fn r15_shell_comment_requires_shell_blank() {
        assert_eq!(
            super::shell_code("echo x\u{a0}#codeflow"),
            "echo x\u{a0}#codeflow"
        );
        assert_eq!(super::shell_code("echo x #codeflow"), "echo x ");
    }
}

#[cfg(test)]
mod r16_core_regressions {
    #[cfg(unix)]
    #[test]
    fn r16_doctor_environment_preserves_non_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let name = "CODEFLOW_R16_DOCTOR_UNREADABLE_UNIQUE";
        std::env::set_var(name, std::ffi::OsString::from_vec(vec![0xff]));
        let actual = super::Options::default().env(name);
        std::env::remove_var(name);
        assert!(actual.is_some());
    }
}

#[cfg(all(test, unix))]
mod r22_regressions {
    use super::*;

    fn opts(root: &Path) -> Options {
        Options {
            project_dir: root.to_str().unwrap().into(),
            harness_home: Some(root.into()),
            ..Options::default()
        }
    }
    fn optional_input(relative: &str, check: fn(&Options) -> CheckResult) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let absent = check(&opts(dir.path()));
        assert_ne!(
            absent.status,
            Status::Fail,
            "absence: {relative}: {}",
            absent.message
        );
        std::os::unix::fs::symlink(dir.path().join("missing"), &path).unwrap();
        let result = check(&opts(dir.path()));
        assert_eq!(
            result.status,
            Status::Fail,
            "{relative}: {}",
            result.message
        );
        assert!(result.message.contains("repair"), "{}", result.message);
    }
    #[test]
    fn r22_codex_input() {
        optional_input(".codex/hooks.json", check_codex);
    }
    #[test]
    fn r22_grok_input() {
        optional_input(".grok/hooks", check_grok);
    }
    #[test]
    fn r22_config_input() {
        optional_input(".codeflow", check_config);
    }
    #[test]
    fn r22_test_config_input() {
        optional_input(".codeflow/test-config.json", check_test_config);
    }
    #[test]
    fn r22_drift_manifest_input() {
        optional_input(".codeflow/manifest.json", check_managed_drift);
    }
    #[test]
    fn r22_ci_manifest_input() {
        optional_input(".codeflow/manifest.json", check_ci_perimeter);
    }
    #[test]
    fn r22_hook_wiring_requires_readable_shim() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(hooks_wiring(dir.path()), Wiring::Read));
        std::fs::create_dir_all(dir.path().join(".codeflow/git-hooks")).unwrap();
        let path = dir.path().join(".codeflow/git-hooks/pre-commit");
        std::os::unix::fs::symlink(dir.path().join("missing"), path).unwrap();
        assert!(matches!(hooks_wiring(dir.path()), Wiring::Unreadable(_)));
    }
    #[test]
    fn r22_grok_empty_listing_and_broken_entry() {
        let dir = tempfile::tempdir().unwrap();
        let hooks = dir.path().join(".grok/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        assert_eq!(check_grok(&opts(dir.path())).status, Status::Pass);
        std::os::unix::fs::symlink(dir.path().join("gone"), hooks.join("guard.json")).unwrap();
        assert_eq!(check_grok(&opts(dir.path())).status, Status::Fail);
    }
    #[test]
    fn r22_json_walk_refuses_unresolved_directory_entry() {
        let dir = tempfile::tempdir().unwrap();
        assert!(walk_json_files(dir.path(), &mut Vec::new()).is_ok());
        std::os::unix::fs::symlink("missing", dir.path().join("subdir")).unwrap();
        assert!(walk_json_files(dir.path(), &mut Vec::new()).is_err());
    }
    #[test]
    fn r22_corrupt_manifest_fails_ci_and_drift() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".codeflow")).unwrap();
        std::fs::write(InstalledManifest::path(dir.path()), "{").unwrap();
        for check in [check_managed_drift, check_ci_perimeter] {
            assert_eq!(check(&opts(dir.path())).status, Status::Fail);
        }
    }
    #[test]
    fn r22_managed_file_read_failure_is_not_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = InstalledManifest::new("0");
        manifest.files.insert(
            "AGENTS.md".into(),
            crate::scaffold::state::InstalledFile {
                src: "AGENTS.md.tmpl".into(),
                ownership: Ownership::ManagedRegion,
                sha256: String::new(),
                exec: false,
            },
        );
        std::fs::create_dir(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            InstalledManifest::path(dir.path()),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert_eq!(check_managed_drift(&opts(dir.path())).status, Status::Pass);
        std::os::unix::fs::symlink("gone", dir.path().join("AGENTS.md")).unwrap();
        assert_eq!(check_managed_drift(&opts(dir.path())).status, Status::Fail);
    }
}
