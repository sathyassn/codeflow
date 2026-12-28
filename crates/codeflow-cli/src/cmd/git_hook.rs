//! `codeflow git-hook
//! <pre-commit|commit-msg|pre-merge-commit|reference-transaction|pre-push>` —
//! the target the `.git/hooks` shims exec (charter §6.1 plane 1). Exit 1
//! blocks the git operation; warn-level findings are printed and let it
//! proceed.

use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Args;
use codeflow_core::hooks::{git_hook, policy::Policy, policy_schema};

/// Which git client hook stage to run.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum StageName {
    PreCommit,
    CommitMsg,
    PreMergeCommit,
    ReferenceTransaction,
    PrePush,
    /// Print this binary's hook capability for the shims (SPC-013 R-85).
    Capabilities,
}

/// The capability the current hook shims need. A shim whose probe does not
/// print exactly this line warns that the binary is older than the shims.
pub const HOOK_CAPABILITY: &str = "hooks 3";
/// The stage names the dispatcher accepts, as git and the shims spell them.
/// The generated policy reference is checked against exactly this set; the
/// shims' capability probe is not a git hook stage.
pub fn stage_names() -> Vec<String> {
    use clap::ValueEnum;
    StageName::value_variants()
        .iter()
        .filter(|stage| !matches!(stage, StageName::Capabilities))
        .filter_map(clap::ValueEnum::to_possible_value)
        .map(|value| value.get_name().to_string())
        .collect()
}

#[derive(Debug, Args)]
pub struct GitHookArgs {
    /// Hook stage (receives git's standard hook arguments).
    #[arg(value_enum)]
    pub stage: StageName,
    /// Arguments passed through by git (e.g. the commit-msg file path,
    /// the pre-push remote name and URL).
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

/// Run the stage; returns the process exit code.
#[must_use]
pub fn run(args: &GitHookArgs) -> i32 {
    if let StageName::Capabilities = args.stage {
        println!("{HOOK_CAPABILITY}");
        return 0;
    }
    if matches!(args.stage, StageName::ReferenceTransaction)
        && args.args.first().map(String::as_str) != Some("prepared")
    {
        // Notifications cannot cancel a transaction and need no repository.
        return 0;
    }
    // A prepared transaction finds its repository twice and changes nothing
    // while it is judged, so it keeps one set of repository facts, as a
    // guard call does (TSK-1275). Nothing is kept past this invocation.
    let _facts = matches!(args.stage, StageName::ReferenceTransaction)
        .then(codeflow_core::hooks::edit_guard::RepoFactsScope::enter);
    let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
    let root = match hook_root(&cwd) {
        Ok(root) => root,
        Err(error) => {
            if matches!(args.stage, StageName::ReferenceTransaction) {
                return refuse_reference_transaction(&error);
            }
            eprintln!(
                "codeflow: cannot read project root: {error}",
                error = crate::cmd::shown(&error)
            );
            return 2;
        }
    };
    // reference-transaction fires on every ref update, including the hundreds
    // of remote-tracking refs a `git fetch` touches. Short-circuit before any
    // policy load or full stdin parse when it cannot apply (charter §6.1
    // performance note; ADR-0007).
    if let StageName::ReferenceTransaction = args.stage {
        return run_reference_transaction(&root, &args.args);
    }

    // The judging binary's identity, for every stage a person reads: the
    // reference-transaction stage above stays silent and cheap.
    for line in git_hook::judging_identity(
        &root,
        env!("CARGO_PKG_VERSION"),
        env!("CODEFLOW_SOURCE_REVISION"),
        env!("CODEFLOW_SOURCE_DIRTY"),
        env!("CODEFLOW_HOOK_INPUT_DIGEST"),
    ) {
        eprintln!("{line}");
    }

    // A policy file that does not validate cannot express the project's intent
    // — fail the commit loudly, naming each offending key, rather than silently
    // enforce the built-in defaults (which could weaken a hardened gate). The
    // commit-msg stage is the loud surface: every commit passes through it,
    // and blocking here never strands a fetch or push mid-flight.
    if matches!(args.stage, StageName::CommitMsg) {
        if let Err(errors) = policy_schema::validate_policy(&root) {
            for e in &errors {
                eprintln!("codeflow commit-msg: policy error: {}", super::shown(e));
            }
            eprintln!(
                "codeflow commit-msg: .codeflow/policy.json is invalid — fix the key(s) above (see `codeflow policy explain`) or remove the file to use the built-in defaults"
            );
            return 1;
        }
    }

    let (policy, _armed) = match Policy::load_effective(&root) {
        Ok(value) => value,
        Err(error) => return policy_unreadable(&error),
    };
    let token = super::integrate_token_present();
    let human = super::human_override_present();

    let (plane, result) = match args.stage {
        StageName::PreCommit => (
            "pre-commit",
            with_landing(
                &root,
                git_hook::pre_commit(&root, &policy.git, token, human),
            ),
        ),
        StageName::CommitMsg => ("commit-msg", commit_msg(&root, &policy, &args.args)),
        StageName::PreMergeCommit => (
            "pre-merge-commit",
            with_landing(
                &root,
                git_hook::pre_merge_commit(&root, &policy.git, token, human),
            ),
        ),
        StageName::ReferenceTransaction | StageName::Capabilities => {
            unreachable!("handled above")
        }
        StageName::PrePush => {
            let stdin = match read_hook_input(std::io::stdin()) {
                Ok(stdin) => stdin,
                Err(error) => {
                    let finding = codeflow_core::remedy::Finding::new(
                        format!("could not read hook stdin: {error}; operation blocked"),
                        codeflow_core::remedy::HOOK_STDIN_UNREAD.remedy(),
                    );
                    eprintln!("{}", finding.line("codeflow pre-push", "error"));
                    return 1;
                }
            };
            let refs = git_hook::parse_push_refs(&stdin);
            let mut result = git_hook::pre_push(&root, &policy.git, &refs, token, human);
            if let Ok(report) = result.as_mut() {
                let remote = args.args.first().map(String::as_str);
                let url = args.args.get(1).map(String::as_str);
                super::push_set::run(&root, &policy.git, &refs, remote, url, report);
                sync_pending_ids(&root, remote, &refs, report);
            }
            ("pre-push", result)
        }
    };

    match result {
        Ok(report) => super::render_stage(plane, &root, &report, 1),
        Err(error) => refuse_hook(plane, &error),
    }
}

/// A stage that goes ahead names the records its merge lands (TSK-1859):
/// `pre-merge-commit`, and `pre-commit` when `git commit` concludes a
/// merge. It prints lines only; it writes and stages nothing.
fn with_landing<E>(
    root: &Path,
    mut result: Result<git_hook::StageReport, E>,
) -> Result<git_hook::StageReport, E> {
    if let Ok(report) = result.as_mut() {
        if !blocks(report) {
            super::work_settle::on_merge(root, report);
        }
    }
    result
}

/// Whether a stage report refuses the operation.
fn blocks(report: &git_hook::StageReport) -> bool {
    report
        .violations
        .iter()
        .any(|v| v.level == codeflow_core::hooks::PolicyLevel::Block)
}

/// `ids sync` in pre-push (SPC-013 R-15): publish pending reservations
/// before code that may carry their records reaches the authority. It warns
/// and continues when the authority is unreachable or is not the push
/// target, blocks on unreadable registry inputs or a number held by a different
/// `uid`, and never runs
/// for a push of the registry itself, so it cannot recurse (R-6).
fn sync_pending_ids(
    root: &Path,
    remote: Option<&str>,
    refs: &[git_hook::PushRef],
    report: &mut git_hook::StageReport,
) {
    use codeflow_core::ids::{issue, IdsError, AUTHORITY, REGISTRY_BRANCH};
    let pushes_code = refs.iter().any(|r| {
        r.remote_branch()
            .is_some_and(|branch| branch != REGISTRY_BRANCH)
            && !r.is_delete()
    });
    if !pushes_code {
        return;
    }
    match issue::has_pending(root) {
        Ok(false) => return,
        Ok(true) => {}
        Err(error) => {
            report
                .violations
                .push(codeflow_core::hooks::Violation::always_blocking(
                    "registry.sync",
                    format!("cannot read pending id reservations: {error}"),
                    "repair the Git repository and registry state, then push again",
                ));
            return;
        }
    }
    if remote != Some(AUTHORITY) {
        report.notes.push(codeflow_core::remedy::Finding::new(
            format!(
                "pending id reservations stay local: this push goes to {}, not the authority `{AUTHORITY}`",
                codeflow_core::git::remote_query::display_url(remote.unwrap_or("an unnamed remote"))
            ),
            codeflow_core::remedy::IDS_PENDING_LOCAL.remedy(),
        ));
        return;
    }
    match issue::sync(root) {
        Ok(synced) if !synced.published.is_empty() => report.status.push(format!(
            "published pending id reservations: {}",
            synced
                .published
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )),
        Ok(_) => {}
        Err(IdsError::Clash(message)) => {
            report
                .violations
                .push(codeflow_core::hooks::Violation::always_blocking(
                "registry.sync",
                message,
                "renumber the unmerged record with `codeflow ids retarget <id>`, then push again",
            ));
        }
        Err(IdsError::Offline(error)) => report.notes.push(codeflow_core::remedy::Finding::new(
            format!(
                "ids sync skipped, reservations stay pending: id authority is offline: {error}"
            ),
            codeflow_core::remedy::IDS_SYNC_FAILED.remedy(),
        )),
        Err(error) => report
            .violations
            .push(codeflow_core::hooks::Violation::always_blocking(
                "registry.sync",
                format!("cannot verify pending id reservations: {error}"),
                "repair the Git repository and registry state, then push again",
            )),
    }
}

/// The project root, found with one set of repository facts so the linked
/// checkouts it validates share one full open (TSK-1275). Outside a
/// reference-transaction nothing is kept past this lookup.
fn hook_root(cwd: &Path) -> Result<PathBuf, String> {
    let _discovery = codeflow_core::hooks::edit_guard::RepoFactsScope::enter();
    super::project_root(cwd)
}

/// Handle `git-hook reference-transaction <state>`. Exit 1 on the `prepared`
/// state cancels the transaction; every other path exits 0.
fn run_reference_transaction(root: &std::path::Path, args: &[String]) -> i32 {
    run_reference_transaction_with_reader(root, args, std::io::stdin())
}

fn run_reference_transaction_with_reader(
    root: &std::path::Path,
    args: &[String],
    reader: impl Read,
) -> i32 {
    // Only the `prepared` phase can cancel a transaction; `committed`/`aborted`
    // are notifications. Bail before touching stdin or policy.
    if args.first().map(String::as_str) != Some("prepared") {
        return 0;
    }
    let stdin = match read_hook_input(reader) {
        Ok(stdin) => stdin,
        Err(error) => {
            // An explicitly inactive policy has nothing to protect. Otherwise
            // unreadable prepared input leaves the transaction unclassifiable,
            // so Git must cancel it instead of silently moving a protected ref.
            let (policy, _armed) = match Policy::load_effective(root) {
                Ok(value) => value,
                Err(error) => return policy_unreadable(&error),
            };
            if !policy.git.local_ref_protection.is_active()
                && !policy.git.delete_protected.is_active()
            {
                return 0;
            }
            eprintln!(
                "codeflow reference-transaction: could not read reference-transaction input ({error}) — operation blocked while ref protection is active", error = crate::cmd::shown(&error)
            );
            return 1;
        }
    };
    // Fast path: no local-branch update in this transaction (e.g. a fetch that
    // only moved remote-tracking refs) — allow without loading policy. On a
    // case-insensitive git directory any written name may fold onto another
    // ref, so every transaction is judged there (TSK-381 SF-4).
    let folds = codeflow_core::hooks::RepoInfo::discover(root)
        .ok()
        .flatten()
        .is_none_or(|info| codeflow_core::hooks::repo::case_insensitive_git_dir(&info.common_dir));
    if !folds
        && !stdin
            .split('\n')
            .any(git_hook::ref_line_touches_local_branch)
    {
        return 0;
    }

    let (policy, _armed) = match Policy::load_effective(root) {
        Ok(value) => value,
        Err(error) => return policy_unreadable(&error),
    };
    let token = super::integrate_token_present();
    let human = super::human_override_present();
    match git_hook::reference_transaction(root, &policy.git, &stdin, token, human) {
        Ok(report) => super::render_stage("reference-transaction", root, &report, 1),
        Err(e) => refuse_reference_transaction(&e),
    }
}

fn refuse_reference_transaction(error: impl std::fmt::Display) -> i32 {
    eprintln!(
        "codeflow reference-transaction: could not evaluate protected-ref transaction ({error}) - operation blocked", error = crate::cmd::shown(&error)
    );
    1
}

// OS text rule (issue 79, `docs/architecture.md`): kept strict, by a recorded
// decision that `remedy_clearing` pins (`HOOK_STDIN_UNREAD`). The refs git
// passes name the branches whose protection is judged, and a ref name that is
// not valid UTF-8 is reported with the rename that clears it, never judged
// under a lossy name.
fn read_hook_input(mut reader: impl Read) -> std::io::Result<String> {
    let mut input = String::new();
    reader.read_to_string(&mut input)?;
    Ok(input)
}

/// Every hook reader error reaches this nonzero refusal boundary.
fn refuse_hook(stage: &str, error: &impl std::fmt::Display) -> i32 {
    let finding = codeflow_core::remedy::Finding::new(
        format!("cannot evaluate {stage}: {error}; operation blocked"),
        codeflow_core::remedy::HOOK_UNEVALUATED.remedy(),
    );
    eprintln!("{}", finding.line(&format!("codeflow {stage}"), "error"));
    1
}

fn commit_msg(
    root: &Path,
    policy: &Policy,
    args: &[String],
) -> Result<git_hook::StageReport, codeflow_core::error::HookError> {
    // Git invokes commit-msg with the message file path relative to its own
    // cwd (the worktree top level), which is also our cwd — read it as-is.
    let msg_file = args.first().map(PathBuf::from).ok_or_else(|| {
        codeflow_core::error::HookError::Config(
            "commit-msg: missing message file argument".to_string(),
        )
    })?;
    let message = std::fs::read_to_string(&msg_file).map_err(|e| {
        codeflow_core::error::HookError::Config(format!(
            "commit-msg: cannot read the message file {}: {e}",
            msg_file.display()
        ))
    })?;
    // Both obtaining errors propagate to the outer nonzero hook refusal.
    let mut report = git_hook::commit_msg_with_files(
        &policy.git,
        &message,
        &staged_files(root)?,
        merge_in_progress(root)?,
        &git_hook::MessageSource::Pending(pending_cleanup(root)?),
    );
    // A commit has no pull request body to settle it with (TSK-147 AC-4).
    git_hook::note_watched_paths(&mut report);
    // After the message checks, the staged scan of an automatic merge, which
    // Git runs no pre-commit for (TSK-412). Git names the file relative to
    // this hook's working directory.
    let cwd = std::env::current_dir().map_err(|e| {
        codeflow_core::error::HookError::Config(format!(
            "commit-msg: cannot read the working directory: {e}"
        ))
    })?;
    let scan = git_hook::commit_msg_secret_scan(root, &policy.git, &cwd.join(&msg_file))?;
    report.violations.extend(scan.violations);
    report.notes.extend(scan.notes);
    report.status.extend(scan.status);
    Ok(report)
}

/// The hook's best-effort inference of Git's cleanup of the commit-msg
/// message file, for early feedback only.
/// Git runs the hook before its cleanup and exports `GIT_EDITOR=:` to it when
/// no editor runs (`-m`, `-F`, `--no-edit`), which keeps `#` lines by
/// default. `commit.cleanup` and the comment prefix come from Git's effective
/// config, `git -c` included, read byte for byte. A command-line `--cleanup`,
/// `-v` or `--no-verbose` is not visible to a hook, so the inference can be
/// wrong in either direction; `codeflow ci` scans the stored message and
/// stays the authority.
fn pending_cleanup(root: &Path) -> Result<git_hook::GitCleanup, codeflow_core::error::HookError> {
    let editor_used = std::env::var_os("GIT_EDITOR").is_none_or(|e| e != ":");
    let mode = git_config_values(root, &["--get", "commit.cleanup"])?.pop();
    // core.commentString and core.commentChar set one value; the last wins.
    let comment = git_config_values(root, &["--get-regexp", r"^core\.comment(char|string)$"])?
        .pop()
        .map(|entry| {
            entry
                .split_once('\n')
                .map_or(String::new(), |(_, v)| v.to_string())
        });
    Ok(git_hook::GitCleanup::resolve(
        mode.as_deref(),
        editor_used,
        comment.as_deref(),
    ))
}

/// The NUL-separated entries of one `git config -z` read in `root`, exact
/// bytes, value text unchanged; empty only when unset, refusal when unreadable.
fn git_config_values(
    root: &Path,
    args: &[&str],
) -> Result<Vec<String>, codeflow_core::error::HookError> {
    let unreadable = |detail: String| {
        codeflow_core::error::HookError::Config(format!(
            "cannot read commit cleanup configuration: {detail}"
        ))
    };
    let out = codeflow_core::git::command()
        .arg("-C")
        .arg(root)
        .args(["config", "-z"])
        .args(args)
        .output()
        .map_err(|error| unreadable(error.to_string()))?;
    if out.status.code() == Some(1) {
        return Ok(Vec::new());
    }
    if !out.status.success() {
        return Err(unreadable(out.status.to_string()));
    }
    let text = String::from_utf8(out.stdout).map_err(|error| unreadable(error.to_string()))?;
    Ok(text.split_terminator('\0').map(str::to_string).collect())
}

/// True while git is creating a real merge commit — `MERGE_HEAD` exists in the
/// git dir. The `Merge ` subject exemption keys off THIS structural fact, not
/// the subject text, so a normal one-parent commit named `Merge ...` is still
/// format- and body-checked.
fn merge_in_progress(root: &Path) -> Result<bool, codeflow_core::error::HookError> {
    let unreadable = |why: String| {
        codeflow_core::error::HookError::Config(format!("cannot read merge state: {why}"))
    };
    let out = codeflow_core::git::command()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--git-dir"])
        .output()
        .map_err(|error| unreadable(error.to_string()))?;
    if !out.status.success() {
        return Err(unreadable(out.status.to_string()));
    }
    let dir = codeflow_core::git::GitName::from_bytes(
        out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout),
    )
    .os_path()
    .map_err(|error| unreadable(error.to_string()))?;
    codeflow_core::hooks::git_hook::merge_head_present(&root.join(dir))
}

/// Files staged for the pending commit (`git diff --cached --name-only`), for
/// the contract-surface tripwire. Unreadable inventory refuses the hook.
fn staged_files(root: &Path) -> Result<Vec<String>, codeflow_core::error::HookError> {
    let unreadable = |why: String| {
        codeflow_core::error::HookError::Config(format!("cannot read staged files: {why}"))
    };
    // Decide first whether this repository and git allow a read that never
    // fetches; the listing below may read promised blobs.
    codeflow_core::hooks::gitleaks::require_offline_objects(root).map_err(unreadable)?;
    let mut command = codeflow_core::git::command();
    codeflow_core::hooks::gitleaks::pin_object_reader(&mut command);
    let out = command
        .arg("-C")
        .arg(root)
        .args(["diff", "--cached", "--name-only", "-z", "--no-renames"])
        .output()
        .map_err(|error| unreadable(error.to_string()))?;
    if !out.status.success() {
        return Err(unreadable(out.status.to_string()));
    }
    if !out.stdout.is_empty() && !out.stdout.ends_with(b"\0") {
        return Err(unreadable("unterminated path inventory".into()));
    }
    Ok(out
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| codeflow_core::git::GitName::from_bytes(path).storage_key())
        .collect())
}

/// A local policy that cannot be read stops the hook. The error can quote a
/// policy value from the checkout, so it is shown escaped (TSK-388).
fn policy_unreadable(error: &str) -> i32 {
    eprintln!("codeflow: cannot read policy: {}", super::shown(&error));
    2
}

#[cfg(test)]
mod tests {

    #[test]
    fn r15_unreadable_cleanup_config_refuses_commit_message() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        assert!(codeflow_core::git::command()
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(".git/config"))
            .unwrap();
        config.write_all(b"[core]\ncommentString = \xff\n").unwrap();
        let message = dir.path().join("message");
        std::fs::write(&message, "fix: preserve names\n\nKeep identity.\n").unwrap();
        assert!(super::commit_msg(
            dir.path(),
            &Policy::default(),
            &[message.to_str().unwrap().to_string()]
        )
        .is_err());
    }

    use super::*;

    #[cfg(unix)]
    #[test]
    fn pending_registry_note_redacts_a_url_used_as_the_remote_name() {
        use std::ffi::OsStr;
        let dir = tempfile::tempdir().unwrap();
        let head = repo_with_commit(dir.path(), &[b"a"]);
        for args in [
            vec!["update-ref", codeflow_core::ids::REGISTRY_REF, &head],
            vec!["remote", "add", "origin", "/unused"],
        ] {
            let args: Vec<_> = args.iter().map(OsStr::new).collect();
            run_git(dir.path(), &args, b"");
        }
        let refs = git_hook::parse_push_refs(&format!(
            "refs/heads/task/example {head} refs/heads/task/example {}\n",
            "0".repeat(40)
        ));
        let mut report = git_hook::StageReport::default();
        sync_pending_ids(
            dir.path(),
            Some("https://u:FAKE_PENDING_TOKEN@host.invalid/repo"),
            &refs,
            &mut report,
        );
        let text = format!("{:?}", report.notes);
        assert_eq!(text.matches("FAKE_PENDING_TOKEN").count(), 0);
        assert!(text.contains("https://***@host.invalid/repo"));
    }

    #[test]
    fn r20_pending_registry_read_failure_blocks_push() {
        let directory = tempfile::tempdir().unwrap();
        assert!(codeflow_core::git::command()
            .arg("-C")
            .arg(directory.path())
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        std::fs::write(directory.path().join(".git/config"), "[invalid\n").unwrap();
        let refs = git_hook::parse_push_refs(&format!(
            "refs/heads/task/example {} refs/heads/task/example {}\n",
            "1".repeat(40),
            "0".repeat(40)
        ));
        let mut report = git_hook::StageReport::default();
        sync_pending_ids(directory.path(), Some("origin"), &refs, &mut report);
        assert!(report.violations.iter().any(|v| v.rule == "registry.sync"));
    }

    struct FailingReader;

    impl Read for FailingReader {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("stdin unavailable"))
        }
    }

    #[test]
    fn r16_hook_obtaining_errors_refuse() {
        let error = read_hook_input(FailingReader).unwrap_err();
        assert_eq!(refuse_hook("pre-push", &error), 1);
        let directory = tempfile::tempdir().unwrap();
        assert!(merge_in_progress(directory.path()).is_err());
        assert!(staged_files(directory.path()).is_err());
    }

    #[test]
    fn prepared_reference_transaction_stdin_failure_blocks_when_policy_is_active() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            1,
            run_reference_transaction_with_reader(
                dir.path(),
                &["prepared".to_string()],
                FailingReader,
            )
        );
    }

    #[test]
    fn prepared_reference_transaction_stdin_failure_passes_when_policy_is_inactive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            dir.path().join(".codeflow/policy.json"),
            r#"{"git":{"local_ref_protection":"off","delete_protected":"off"}}"#,
        )
        .unwrap();
        assert_eq!(
            0,
            run_reference_transaction_with_reader(
                dir.path(),
                &["prepared".to_string()],
                FailingReader,
            )
        );
    }

    struct PanicReader;

    impl Read for PanicReader {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            panic!("notification phase must not read stdin")
        }
    }

    #[test]
    fn reference_transaction_notification_phases_do_not_read_stdin() {
        let dir = tempfile::tempdir().unwrap();
        for phase in ["committed", "aborted"] {
            assert_eq!(
                0,
                run_reference_transaction_with_reader(
                    dir.path(),
                    &[phase.to_string()],
                    PanicReader,
                ),
                "{phase}"
            );
        }
    }

    /// Kept strict (issue 79, pinned by `remedy_clearing`): refs that are not
    /// valid UTF-8 are not read, and the hook reports why instead of judging
    /// a branch under a lossy name.
    #[test]
    fn hook_stdin_that_is_not_utf8_is_not_read() {
        let error = read_hook_input(&b"0 1 refs/heads/caf\xe9\n"[..]).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(refuse_hook("pre-push", &error), 1);
        assert_eq!(
            read_hook_input(&b"0 1 refs/heads/cafe\n"[..]).unwrap(),
            "0 1 refs/heads/cafe\n"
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

    /// Issue 79: a staged path that is not valid UTF-8 keeps its exact bytes
    /// in its key, so it never reads as a lossy lookalike of another path.
    #[cfg(unix)]
    #[test]
    fn staged_paths_that_differ_in_an_invalid_byte_stay_two() {
        let dir = tempfile::tempdir().unwrap();
        repo_with_commit(dir.path(), &[b"a"]);
        stage_paths(dir.path(), &[b"caf\xe9", "caf\u{fffd}".as_bytes()]);
        let files = staged_files(dir.path()).unwrap();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files.contains(&"caf\u{fffd}".to_string()));
        assert!(files.contains(&codeflow_core::git::GitName::from_bytes(b"caf\xe9").storage_key()));
    }
}
