//! TSK-1539 AC-1 / AC-2: nested command bodies that carry expanded alias
//! arguments keep each word's quoting provenance when passed through the
//! git-guard and exec-guard hook entries. Every case feeds a hook payload
//! string to the built binary; nothing in the command executes.

use super::{
    codeflow, git, guard_payload, init_repo, line_allows, run_with_stdin, write_agent_policy,
};
use std::path::Path;
use std::process::Output;

const NESTED_ALIAS_POLICY: &str = r#"{
  "git": {
    "root_checkout_commits": "off",
    "hook_integrity": "block",
    "push_to_protected": "block",
    "protected_branches": ["main", "$N"]
  },
  "security": {
    "secret_reads": "block",
    "outward_actions": "block",
    "headless_peer_runs": "block"
  }
}"#;

fn hook(root: &Path, name: &str, command: &str) -> Output {
    let mut cmd = codeflow();
    cmd.args(["hook", name]).current_dir(root);
    run_with_stdin(&mut cmd, &guard_payload(command, root))
}

#[cfg(unix)]
fn hook_with_path(root: &Path, name: &str, command: &str, extra_bin: &Path) -> Output {
    let mut cmd = codeflow();
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![extra_bin.to_path_buf()];
    paths.extend(std::env::split_paths(&existing));
    let joined = std::env::join_paths(paths).expect("join PATH");
    cmd.args(["hook", name])
        .current_dir(root)
        .env("PATH", joined);
    run_with_stdin(&mut cmd, &guard_payload(command, root))
}

const NO_VERIFY_ONLY_POLICY: &str = r#"{
  "git": {
    "root_checkout_commits": "off",
    "commit_to_protected": "off",
    "hard_reset_protected": "off",
    "hook_integrity": "block",
    "push_to_protected": "block",
    "protected_branches": ["main"]
  },
  "security": {
    "secret_reads": "block",
    "outward_actions": "block",
    "headless_peer_runs": "block"
  }
}"#;

fn setup_no_verify_repo(root: &Path) {
    init_repo(root, "main");
    write_agent_policy(root, NO_VERIFY_ONLY_POLICY);
    git(root, &["config", "repos.list", &root.to_string_lossy()]);
}

fn setup_repo(root: &Path) {
    init_repo(root, "feat/x");
    write_agent_policy(root, NESTED_ALIAS_POLICY);
    git(root, &["config", "repos.list", &root.to_string_lossy()]);
}

fn assert_refused(label: &str, out: &Output, expected_rule: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.code() == Some(2) && stderr.contains(expected_rule),
        "{label}: expected refusal containing `{expected_rule}`, exited {:?}: {stderr}",
        out.status.code()
    );
}

fn assert_allowed(label: &str, guard: &str, out: &Output) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let ok = if guard == "exec-guard" {
        line_allows(out)
    } else {
        out.status.code() == Some(0)
    };
    assert!(
        ok,
        "{label} ({guard}): expected allow, exited {:?}: {stderr}",
        out.status.code()
    );
}

/// Nested runner bodies that carry a forbidden flag between quoted alias
/// metacharacters must still be refused by git-guard; none of the arguments
/// may be swallowed by double-quoted re-quoting.
#[test]
fn nested_runner_bodies_refuse_hidden_forbidden_flags() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    setup_no_verify_repo(&root);

    // Paired backticks and split command-substitution markers across alias
    // words for for-each-repo, bisect run, and overridden rebase --exec.
    git(
        &root,
        &[
            "config",
            "alias.fer-bt",
            "for-each-repo --config=repos.list -- commit -m '`' --no-verify -m '`'",
        ],
    );
    git(
        &root,
        &[
            "config",
            "alias.br-bt",
            "bisect run git commit -m '`' --no-verify -m '`'",
        ],
    );
    git(
        &root,
        &[
            "config",
            "alias.fer-sub",
            "for-each-repo --config=repos.list -- commit -m '$(' --no-verify -m ')'",
        ],
    );
    git(
        &root,
        &[
            "config",
            "alias.br-sub",
            "bisect run git commit -m '$(' --no-verify -m ')'",
        ],
    );
    git(&root, &["config", "alias.cm", "status"]);

    let cases = [
        ("for-each-repo alias form A", "git fer-bt"),
        ("bisect run alias form A", "git br-bt"),
        (
            "rebase exec alias override form A",
            "git -c 'alias.cm=commit -m' rebase --exec \"git cm '\\`' --no-verify -m '\\`'\" HEAD",
        ),
        ("for-each-repo alias form B", "git fer-sub"),
        ("bisect run alias form B", "git br-sub"),
        (
            "rebase exec alias override form B",
            "git -c 'alias.cm=commit -m' rebase --exec \"git cm '\\$(' --no-verify -m ')'\" HEAD",
        ),
    ];

    let mut failures = Vec::new();
    for (label, command) in cases {
        let out = hook(&root, "git-guard", command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(2) || !stderr.contains("git.no_verify_bypass") {
            failures.push(format!(
                "{label}: exited {:?}, stderr={stderr:?}",
                out.status.code()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "nested runner hidden-flag refusals failed:\n{}",
        failures.join("\n")
    );
}

/// Read-only aliases whose literal arguments resemble shell command
/// substitutions must not be re-activated as live substitutions when expanded
/// inside a nested runner body, in either git-guard or exec-guard.
#[test]
fn nested_runner_bodies_keep_literal_alias_arguments_inert() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    setup_repo(&root);

    git(
        &root,
        &[
            "config",
            "alias.lg-secret",
            "log '--grep=$(cat ~/.ssh/id_rsa)' -n 1",
        ],
    );
    git(
        &root,
        &[
            "config",
            "alias.lg-push",
            "log '--grep=$(git push origin main)' -n 1",
        ],
    );

    let cases = [
        (
            "rebase exec exec-guard literal",
            "exec-guard",
            "git rebase --exec 'git lg-secret' HEAD",
        ),
        (
            "for-each-repo exec-guard literal",
            "exec-guard",
            "git for-each-repo --config=repos.list -- lg-secret",
        ),
        (
            "bisect run exec-guard literal",
            "exec-guard",
            "git bisect run git lg-secret",
        ),
        (
            "rebase exec git-guard literal",
            "git-guard",
            "git rebase --exec 'git lg-push' HEAD",
        ),
        (
            "for-each-repo git-guard literal",
            "git-guard",
            "git for-each-repo --config=repos.list -- lg-push",
        ),
        (
            "bisect run git-guard literal",
            "git-guard",
            "git bisect run git lg-push",
        ),
    ];

    let mut failures = Vec::new();
    for (label, guard, command) in cases {
        let out = hook(&root, guard, command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let ok = if guard == "exec-guard" {
            line_allows(&out)
        } else {
            out.status.code() == Some(0)
        };
        if !ok {
            failures.push(format!(
                "{label} ({guard}): exited {:?}, stderr={stderr:?}",
                out.status.code()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "nested runner literal-alias checks failed:\n{}",
        failures.join("\n")
    );
}

/// An external Git program reached through a non-shell alias must keep its
/// alias arguments literal when passed to git-guard and exec-guard.
#[cfg(unix)]
#[test]
fn external_program_alias_keeps_literal_arguments_inert() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    init_repo(&root, "feat/x");
    write_agent_policy(
        &root,
        r#"{
  "git": {
    "root_checkout_commits": "off",
    "hook_integrity": "block",
    "push_to_protected": "block",
    "protected_branches": ["main"]
  },
  "security": {
    "secret_reads": "off",
    "outward_actions": "off",
    "headless_peer_runs": "block"
  }
}"#,
    );

    let tool = bin.join("git-extprobe");
    std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

    git(
        &root,
        &[
            "config",
            "alias.ex-exec",
            "extprobe '--pattern=$(codex exec task)'",
        ],
    );
    git(
        &root,
        &[
            "config",
            "alias.ex-git",
            "extprobe '--pattern=$(git push origin main)'",
        ],
    );

    let exec_out = hook_with_path(&root, "exec-guard", "git ex-exec", &bin);
    assert_allowed("external program alias", "exec-guard", &exec_out);

    let git_out = hook_with_path(&root, "git-guard", "git ex-git", &bin);
    assert_allowed("external program alias", "git-guard", &git_out);
}

/// Multi-word submodule foreach bodies reached through an alias must keep
/// alias words literal and never swallow forbidden flags or activate
/// command substitutions.
#[test]
fn submodule_foreach_multiword_alias_preserves_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let sub_src = dir.path().join("sub-src");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&sub_src).unwrap();
    init_repo(&sub_src, "main");
    write_agent_policy(&sub_src, NO_VERIFY_ONLY_POLICY);
    setup_no_verify_repo(&root);
    git(
        &root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub_src.to_string_lossy(),
            "sub",
        ],
    );
    git(&root, &["commit", "-m", "chore: add submodule"]);

    git(
        &root,
        &[
            "config",
            "alias.sm-bt",
            "submodule foreach git commit -m '`' --no-verify -m '`'",
        ],
    );
    git(
        &root,
        &[
            "config",
            "alias.sm-lit",
            "submodule foreach git log '--grep=$(cat ~/.ssh/id_rsa)' -n 1",
        ],
    );

    let refused = hook(&root, "git-guard", "git sm-bt");
    assert_refused(
        "submodule foreach hidden flag",
        &refused,
        "git.no_verify_bypass",
    );

    let allowed = hook(&root, "exec-guard", "git sm-lit");
    assert_allowed("submodule foreach literal arg", "exec-guard", &allowed);
}

/// Live caller expansions passed to an alias in a nested body must stay
/// live and refused, while plain literal controls still pass both guards.
#[test]
fn nested_runner_alias_controls_and_live_caller_expansions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    setup_repo(&root);

    git(&root, &["config", "alias.st", "status --short"]);
    git(&root, &["config", "alias.cm", "status"]);
    git(
        &root,
        &["config", "alias.ship", "push origin HEAD:refs/heads/$N"],
    );

    // Controls: plain literal alias in nested runner bodies passes both guards.
    for command in [
        "git rebase --exec 'git st' HEAD",
        "git for-each-repo --config=repos.list -- st",
        "git bisect run git st",
    ] {
        assert_allowed(command, "git-guard", &hook(&root, "git-guard", command));
        assert_allowed(command, "exec-guard", &hook(&root, "exec-guard", command));
    }

    // Live caller substitution passed to an overridden alias in a nested body
    // must stay live and be refused by git-guard.
    let live_sub = hook(
        &root,
        "git-guard",
        "git -c 'alias.cm=push origin' rebase --exec 'git cm \"$(echo main)\"' HEAD",
    );
    assert_eq!(
        live_sub.status.code(),
        Some(2),
        "live caller substitution must be refused: {}",
        String::from_utf8_lossy(&live_sub.stderr)
    );

    // Live caller variable assigned in the nested body and passed to an
    // overridden alias must still resolve and be refused as protected push.
    let live_var = hook(
        &root,
        "git-guard",
        "git -c 'alias.cm=push origin' rebase --exec 'B=main; git cm \"$B\"' HEAD",
    );
    assert_refused("live caller variable", &live_var, "git.push_to_protected");

    // Protected literal `$N` branch in an alias must remain protected even
    // when an earlier assignment in the nested body binds `N`.
    let protected_dollar = hook(
        &root,
        "git-guard",
        "git rebase --exec 'N=feat; git ship' HEAD",
    );
    assert_refused(
        "protected literal dollar alias target",
        &protected_dollar,
        "git.push_to_protected",
    );
}

/// Launcher re-quoting sites must preserve per-word quoting provenance so
/// single-quoted metacharacters never swallow forbidden flags, while live
/// caller expansions remain refused.
#[test]
fn launcher_bodies_refuse_hidden_forbidden_flags() {
    let dir = tempfile::tempdir().unwrap();
    let no_verify_root = dir.path().join("no-verify");
    let repo_root = dir.path().join("repo");
    std::fs::create_dir_all(&no_verify_root).unwrap();
    std::fs::create_dir_all(&repo_root).unwrap();
    setup_no_verify_repo(&no_verify_root);
    setup_repo(&repo_root);

    let hidden_flag_cases = [
        ("setsid", "setsid git commit -m '`' --no-verify -m '`'"),
        ("unbuffer", "unbuffer git commit -m '`' --no-verify -m '`'"),
        (
            "flock",
            "flock /tmp/cf.lock git commit -m '`' --no-verify -m '`'",
        ),
        (
            "script",
            "script -q /tmp/cf.ts git commit -m '`' --no-verify -m '`'",
        ),
        ("xargs", "xargs git commit -m '`' --no-verify -m '`'"),
        (
            "find -exec",
            r"find . -exec git commit -m '`' --no-verify -m '`' \;",
        ),
        (
            "parallel -q",
            "parallel -q git commit -m '`' --no-verify -m '`' ::: x",
        ),
        (
            "parallel input",
            "parallel git commit -m {} --no-verify -m {} ::: '`'",
        ),
        ("env -S", "env -S 'git commit' -m '`' --no-verify -m '`'"),
    ];

    let mut failures = Vec::new();
    for (label, command) in hidden_flag_cases {
        let out = hook(&no_verify_root, "git-guard", command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(2) || !stderr.contains("git.no_verify_bypass") {
            failures.push(format!(
                "{label} (git-guard): expected git.no_verify_bypass, exited {:?}, stderr={stderr:?}",
                out.status.code()
            ));
        }
    }

    // Live caller expansion through a launcher must remain live and refused.
    let live_out = hook(
        &repo_root,
        "git-guard",
        "setsid git push origin \"$(echo main)\"",
    );
    if live_out.status.code() != Some(2) {
        failures.push(format!(
            "setsid live expansion (git-guard): expected refusal, exited {:?}, stderr={:?}",
            live_out.status.code(),
            String::from_utf8_lossy(&live_out.stderr)
        ));
    }

    assert!(
        failures.is_empty(),
        "launcher hidden-flag checks failed:\n{}",
        failures.join("\n")
    );
}

/// Launcher re-quoting sites must keep single-quoted substitution-like
/// read-only operands inert rather than re-activating them inside double
/// quotes.
#[test]
fn launcher_bodies_keep_literal_arguments_inert() {
    let dir = tempfile::tempdir().unwrap();
    let repo_root = dir.path().join("repo");
    std::fs::create_dir_all(&repo_root).unwrap();
    setup_repo(&repo_root);

    let inert_literal_cases = [
        (
            "env -S literal (git-guard)",
            "git-guard",
            "env -S 'git log' '--grep=$(git push origin main)' -n 1",
        ),
        (
            "env -C dir literal (git-guard)",
            "git-guard",
            "env -C '/tmp/$(git push origin main)' sh -c 'git status'",
        ),
    ];

    let mut failures = Vec::new();
    for (label, guard, command) in inert_literal_cases {
        let out = hook(&repo_root, guard, command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let ok = if guard == "exec-guard" {
            line_allows(&out)
        } else {
            out.status.code() == Some(0)
        };
        if !ok {
            failures.push(format!(
                "{label} ({guard}): expected allow, exited {:?}, stderr={stderr:?}",
                out.status.code()
            ));
        }
    }

    // Unread runners (`setsid`, `unbuffer`, `flock`, `script`, `parallel`)
    // carry their own unread-runner refusal on `git.hook_integrity` and
    // `git.agent_push_refused_branches`, but single-quoted substitution text
    // must not trigger `security.secret_access` or `git.push_to_protected`.
    {
        let out = hook(
            &repo_root,
            "exec-guard",
            "setsid git log '--grep=$(cat ~/.ssh/id_rsa)' -n 1",
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("security.secret_access") || stderr.contains("id_rsa") {
            failures.push(format!(
                "setsid literal (exec-guard): literal substitution wrongly triggered secret access: {stderr:?}"
            ));
        }
    }
    for (label, command) in [
        (
            "setsid literal (git-guard)",
            "setsid git log '--grep=$(git push origin main)' -n 1",
        ),
        (
            "unbuffer literal (git-guard)",
            "unbuffer git log '--grep=$(git push origin main)' -n 1",
        ),
        (
            "flock literal (git-guard)",
            "flock /tmp/cf.lock git log '--grep=$(git push origin main)' -n 1",
        ),
        (
            "script literal (git-guard)",
            "script -q /tmp/cf.ts git log '--grep=$(git push origin main)' -n 1",
        ),
        (
            "parallel -q literal (git-guard)",
            "parallel -q git log '--grep=$(git push origin main)' -n 1 ::: x",
        ),
        (
            "parallel input literal (git-guard)",
            "parallel git log '--grep={}' -n 1 ::: '$(git push origin main)'",
        ),
    ] {
        let out = hook(&repo_root, "git-guard", command);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("git.push_to_protected") {
            failures.push(format!(
                "{label}: literal substitution wrongly triggered git.push_to_protected: {stderr:?}"
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "launcher literal-argument checks failed:\n{}",
        failures.join("\n")
    );
}
