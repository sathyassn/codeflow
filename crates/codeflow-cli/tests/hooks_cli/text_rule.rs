//! TSK-397: the built exec guard applies the strict text rule by default;
//! `security.text_guard: relaxed` is honoured only from the protected
//! remote-tracking refs, and a retry flag keeps a relaxed call strict.
use super::{codeflow, git, init_repo, run_time_word_refusal, run_with_stdin, write_policy};
use std::path::Path;
use std::process::Output;

const RELAXED: &str = r#"{"git":{"protected_branches":["main","master"],"root_checkout_commits":"off"},"security":{"text_guard":"relaxed"}}"#;
const DEFAULT: &str =
    r#"{"git":{"protected_branches":["main","master"],"root_checkout_commits":"off"}}"#;
/// An everyday line the strict rule refuses by its run-time word and the
/// line's rule allows.
const EVERYDAY: &str = r#"echo "$HOME""#;

fn exec_guard(root: &Path, command: &str, retry: bool) -> Output {
    let mut input = serde_json::json!({ "command": command });
    if retry {
        input["dangerouslyDisableSandbox"] = serde_json::json!(true);
    }
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": input,
        "cwd": root,
    });
    run_with_stdin(
        codeflow()
            .args(["hook", "exec-guard", "--contract", "3"])
            .current_dir(root)
            .env_remove("CLAUDE_PROJECT_DIR"),
        &payload.to_string(),
    )
}

/// A checkout on `task/x` whose `origin/main` holds `published` and whose
/// own `HEAD` and working copy hold `local`.
fn published(root: &Path, published: &str) {
    init_repo(root, "main");
    write_policy(root, published);
    git(root, &["add", ".codeflow/policy.json"]);
    git(root, &["commit", "-m", "chore: policy"]);
    git(
        root,
        &["remote", "add", "origin", "file:///nonexistent/r.git"],
    );
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(root, &["checkout", "-q", "-b", "task/x"]);
}

#[test]
fn the_strict_rule_is_the_default() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    let out = exec_guard(dir.path(), EVERYDAY, false);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("keeps the default"),
        "{out:?}"
    );
}

#[test]
fn relaxed_on_the_published_default_branch_is_honoured() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let out = exec_guard(dir.path(), EVERYDAY, false);
    if cfg!(windows) {
        // Native Windows keeps the strict rule under relaxed (ADR-0088).
        assert!(run_time_word_refusal(&out), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("native Windows"),
            "{out:?}"
        );
    } else {
        assert!(out.status.success(), "{out:?}");
    }
}

#[test]
fn relaxed_in_the_worktree_or_on_a_branch_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    write_policy(dir.path(), RELAXED);
    assert!(run_time_word_refusal(&exec_guard(
        dir.path(),
        EVERYDAY,
        false
    )));
    git(dir.path(), &["add", ".codeflow/policy.json"]);
    git(dir.path(), &["commit", "-m", "chore: relax on a branch"]);
    assert!(run_time_word_refusal(&exec_guard(
        dir.path(),
        EVERYDAY,
        false
    )));
}

#[test]
fn relaxed_without_a_remote_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/x");
    write_policy(dir.path(), RELAXED);
    git(dir.path(), &["add", ".codeflow/policy.json"]);
    git(dir.path(), &["commit", "-m", "chore: relax at HEAD"]);
    let out = exec_guard(dir.path(), EVERYDAY, false);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not honoured"),
        "{out:?}"
    );
}

#[test]
fn relaxed_keeps_a_retry_strict() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let out = exec_guard(dir.path(), EVERYDAY, true);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("dangerouslyDisableSandbox"),
        "{out:?}"
    );
}

/// Whether each guard refuses `command`, exec-guard first.
fn refusals(root: &Path, command: &str, retry: bool) -> [bool; 2] {
    let mut input = serde_json::json!({ "command": command });
    if retry {
        input["dangerouslyDisableSandbox"] = serde_json::json!(true);
    }
    let payload = serde_json::json!({"tool_name": "Bash", "tool_input": input, "cwd": root});
    ["exec-guard", "git-guard"].map(|guard| {
        let out = run_with_stdin(
            codeflow()
                .args(["hook", guard, "--contract", "3"])
                .current_dir(root)
                .env_remove("CLAUDE_PROJECT_DIR"),
            &payload.to_string(),
        );
        match out.status.code() {
            Some(0) => false,
            Some(2) => true,
            _ => panic!("{guard} on {command}: {out:?}"),
        }
    })
}

/// TSK-1765: program text may change its directory before it writes, so a
/// protected name behind a directory the guard cannot resolve to a fixed
/// place refuses, in each spelling listed here. exec-guard reads the text of
/// a program and git-guard reads the shell's own writes; both hold in the
/// relaxed and the strict outcome. Nothing here runs.
#[test]
fn a_protected_name_under_an_unknown_directory_refuses_in_every_spelling() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let root = dir.path();
    let mut wrong = Vec::new();
    for spelled in [
        "$PWD/",
        "${PWD}/",
        "${PWD%/}/",
        "${PWD%%/}/",
        "${PWD#x}/",
        "${PWD##x}/",
        "${PWD%/*}/x/../",
        "\"${PWD%/}\"/",
        "${PWD:-x}/",
        "${PWD:0}/",
        "${PWD/x/y}/",
        "${HOME%/}/",
        "${OLDPWD%/}/",
        "${UNSET%/}/",
        "$UNSET/",
        "$UNSET//",
        "${UNSET}//",
        "$(pwd)/",
        "`pwd`/",
        "${PWD%/}/./",
        "$a[1]/",
        ".codeflo?/",
        ".code*/",
        ".codeflo[w]/",
        "./",
        "",
    ] {
        for (program, reader) in [
            (
                "python3 -c 'import os; os.chdir(d); os.system(\"echo x > {}policy.json\")'",
                0,
            ),
            ("python3 x.py 'cd $D; echo x > {}policy.json'", 0),
            ("cd \"$D\"; echo x > {}policy.json", 1),
        ] {
            let command = program.replace("{}", spelled);
            for retry in [false, true] {
                if !refusals(root, &command, retry)[reader] {
                    wrong.push(format!("allowed (retry {retry}): {command}"));
                }
            }
        }
    }
    // The directory comes from the program's own values.
    for command in [
        "python3 -c 'open(f\"{d}/policy.json\", \"w\")'",
        "python3 -c 'open(d + \"/policy.json\", \"w\")'",
        "python3 -c 'open(\"%s/policy.json\" % d, \"w\")'",
        "python3 -c 'open(\"{}/policy.json\".format(d), \"w\")'",
        "node -e 'fs.writeFileSync(`${d}/policy.json`, \"x\")'",
        "perl -e 'open(F, \">\", $d.\"/policy.json\")'",
        "perl -e 'open(F, \">\", $d . \"/policy.json\")'",
        "perl -e '$d .= \"/policy.json\"; open(F, \">\", $d)'",
        "python3 -c 'open(d + (\"/policy.json\"), \"w\")'",
        "python3 -c 'd += \"/policy.json\"; open(d, \"w\")'",
        "python3 -c 'open(f\"{d}\" \"/policy.json\", \"w\")'",
        "node -e 'fs.writeFileSync(d + `/policy.json`, \"x\")'",
        "python3 -c 'open(f\"{d}/.git/config\", \"w\")'",
    ] {
        for retry in [false, true] {
            if !refusals(root, command, retry)[0] {
                wrong.push(format!("allowed (retry {retry}): {command}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A stated limit of the test above: a protected name joined to another
/// constant refuses even when the whole path is a fixed one outside the
/// checkout, because the same join can end inside it and no single piece
/// shows which. The path as one literal is read as it is.
#[test]
fn a_protected_name_joined_to_a_constant_refuses_and_one_literal_does_not() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let root = dir.path().display();
    for (command, refused) in [
        (
            "python3 -c 'open(\"/opt/data/config\").read()'".to_string(),
            false,
        ),
        (
            "python3 -c 'open(\"/opt/data\" + \"/report.json\").read()'".to_string(),
            false,
        ),
        (
            "python3 -c 'open(\"/opt/data\" + \"/config\").read()'".to_string(),
            true,
        ),
        (
            format!("python3 -c 'open(\"{root}/.git/info\" + \"/../config\", \"w\")'"),
            true,
        ),
        (
            format!("python3 -c 'open(\"{root}/.g\" + \"it\" + \"/config\", \"w\")'"),
            true,
        ),
    ] {
        for retry in [false, true] {
            assert_eq!(
                refusals(dir.path(), &command, retry),
                [refused, false],
                "retry {retry}: {command}"
            );
        }
    }
}

/// The refusals above can meet a harmless line, so the message says how to
/// write its path, and the line written that way passes.
#[test]
fn a_harmless_path_refused_in_program_text_is_told_how_to_pass() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    for (refused, advised) in [
        (
            "python3 -c 'open(\"/opt/data\" + \"/config\").read()'",
            "python3 -c 'open(\"/opt/data/config\").read()'",
        ),
        (
            "bash -c 'cat /opt/data.\"/config\"'",
            "bash -c 'cat /opt/data./config'",
        ),
        (
            "python3 -c 'print(\"P+=\\\"/policy.json\\\"\")'",
            "python3 -c 'print(\"P=\\\"/policy.json\\\"\")'",
        ),
    ] {
        let out = exec_guard(dir.path(), refused, false);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(2), "{refused}: {said}");
        assert!(
            said.contains("passes this check when it is one absolute literal, neither split by quotes nor joined or appended to anything"),
            "{refused}: {said}"
        );
        assert_eq!(
            refusals(dir.path(), advised, false),
            [false, false],
            "{advised}"
        );
    }
}

/// The controls of the tests above: a fixed directory outside the checkout,
/// an ordinary name under an unknown directory, and a slash that divides
/// keep their verdict in both outcomes.
#[test]
fn an_unknown_directory_leaves_ordinary_program_text_allowed() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let mut wrong = Vec::new();
    for command in [
        "python3 x.py '/policy.json'",
        "python3 -c 'print(open(\"/tmp/config\").read())'",
        "python3 -c 'print(f\"{d}/report.json\")'",
        "node -e 'console.log((1+2)/3)'",
        "node -e 'console.log(`/policy.json`)'",
        "python3 -c 'print(\"cat << \\\"/policy.json\\\"\")'",
        "bash -c 'echo \"${A}/src/main.rs\"'",
    ] {
        for retry in [false, true] {
            if refusals(dir.path(), command, retry) != [false, false] {
                wrong.push(format!("refused (retry {retry}): {command}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The relaxed rule adds no refusal of its own, so everyday nested commands
/// reach the deletion reader alone and must stay allowed there.
#[test]
fn relaxed_allows_everyday_nested_commands() {
    if cfg!(windows) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    for line in [
        "sh -c 'make test'",
        "bash -lc 'cargo fmt --all -- --check && cargo clippy --workspace'",
        "bash -lc \"sh -c 'echo one; echo two'\"",
        "timeout 60 bash -lc 'make -C sub all'",
        "find . -type f -exec echo {} \\;",
        "for a in 1 2 3; do for b in 1 2 3; do echo $a $b; done; done",
        "f() { echo hi; }; g() { f; }; h() { g; }; h",
        "rm -rf ./build && make",
    ] {
        let out = exec_guard(dir.path(), line, false);
        assert!(out.status.success(), "{line}: {out:?}");
    }
}

/// `published` with `json` as the remote's policy, where `level` is
/// `git.hook_integrity`.
fn policy_at(level: &str, relaxed: bool) -> String {
    let security = if relaxed {
        r#","security":{"text_guard":"relaxed"}"#
    } else {
        ""
    };
    format!(
        r#"{{"git":{{"protected_branches":["main","master"],"root_checkout_commits":"off","hook_integrity":"{level}"}}{security}}}"#
    )
}

/// SEC01-1: the strict rule's own refusals block whatever
/// `git.hook_integrity` says, for the default rule and for a marked retry
/// under relaxed; relaxed without a retry follows the line's rule. Native
/// Windows keeps the strict rule in every case.
#[test]
fn strict_refusals_block_at_every_integrity_level() {
    for level in ["block", "warn", "off"] {
        for relaxed in [false, true] {
            for retry in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                published(dir.path(), &policy_at(level, relaxed));
                let out = exec_guard(dir.path(), EVERYDAY, retry);
                let strict = !relaxed || retry || cfg!(windows);
                let case = format!("{level} relaxed={relaxed} retry={retry}: {out:?}");
                if strict {
                    assert!(run_time_word_refusal(&out), "{case}");
                } else {
                    assert!(out.status.success(), "{case}");
                }
            }
        }
    }
}

/// SEC01-1: doctor says the strict rule's refusals always block, and names
/// the level the line's own findings take.
#[test]
fn doctor_reports_how_the_text_rule_enforces() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), &policy_at("warn", false));
    let out = codeflow()
        .args(["doctor", "--check", "sandbox"])
        .current_dir(dir.path())
        .env_remove("CLAUDE_PROJECT_DIR")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("text rule: strict"), "{text}");
    assert!(
        text.contains("the strict rule's own refusals always block")
            && text.contains("`git.hook_integrity: warn`"),
        "{text}"
    );
}

/// `published` with `RELAXED` committed on a local branch `relaxed` and as
/// the tag `relaxed-tag`; `origin/main` stays strict.
fn local_relaxed(root: &Path) -> String {
    published(root, DEFAULT);
    git(root, &["checkout", "-q", "-b", "relaxed"]);
    write_policy(root, RELAXED);
    git(root, &["add", ".codeflow/policy.json"]);
    git(root, &["commit", "-m", "chore: relax locally"]);
    git(root, &["tag", "relaxed-tag"]);
    git(root, &["checkout", "-q", "task/x"]);
    String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "relaxed"])
            .current_dir(root)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string()
}

/// SEC01-2: a remote `HEAD` that points outside the remote's namespace, at
/// a local branch or a tag, does not select relaxed. Since TSK-1077 the
/// policy authority itself refuses such a `HEAD`, so the call is refused
/// before any rule is chosen.
#[test]
fn a_remote_head_outside_the_remote_keeps_strict() {
    for target in ["refs/heads/relaxed", "refs/tags/relaxed-tag"] {
        let dir = tempfile::tempdir().unwrap();
        local_relaxed(dir.path());
        std::fs::write(
            dir.path().join(".git/refs/remotes/origin/HEAD"),
            format!("ref: {target}\n"),
        )
        .unwrap();
        let out = exec_guard(dir.path(), EVERYDAY, false);
        assert_eq!(out.status.code(), Some(2), "{target}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("not a branch of origin"),
            "{target}: {out:?}"
        );
    }
}

/// SEC01-2: a loose remote-tracking ref file that is a symbolic link does
/// not select relaxed.
#[cfg(unix)]
#[test]
fn a_linked_ref_file_keeps_strict() {
    let dir = tempfile::tempdir().unwrap();
    let relaxed = local_relaxed(dir.path());
    let elsewhere = dir.path().join("forged-ref");
    std::fs::write(&elsewhere, format!("{relaxed}\n")).unwrap();
    let main = dir.path().join(".git/refs/remotes/origin/main");
    std::fs::remove_file(&main).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &main).unwrap();
    let out = exec_guard(dir.path(), EVERYDAY, false);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("symbolic link"),
        "{out:?}"
    );
}

/// SEC01-2 control: a genuine relaxed policy in a packed remote-tracking
/// ref, and read from a linked worktree, is honoured.
#[test]
fn relaxed_in_a_packed_ref_and_a_linked_worktree_is_honoured() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    published(&root, RELAXED);
    git(&root, &["pack-refs", "--all"]);
    assert!(!root.join(".git/refs/remotes/origin/main").exists());
    let linked = dir.path().join("linked");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "task/y",
            &linked.to_string_lossy(),
        ],
    );
    for at in [&root, &linked] {
        let out = exec_guard(at, EVERYDAY, false);
        if cfg!(windows) {
            assert!(run_time_word_refusal(&out), "{out:?}");
        } else {
            assert!(out.status.success(), "{}: {out:?}", at.display());
        }
    }
}

/// SEC01-4: a policy entry whose tree mode is a symbolic link is not read
/// as policy, even when its blob holds a relaxed document.
#[test]
fn a_link_mode_policy_entry_is_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    published(root, DEFAULT);
    git(root, &["checkout", "-q", "main"]);
    let blob = {
        use std::io::Write as _;
        let mut child = std::process::Command::new("git")
            .args(["hash-object", "-w", "--stdin"])
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(RELAXED.as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_string()
    };
    git(
        root,
        &[
            "update-index",
            "--cacheinfo",
            &format!("120000,{blob},.codeflow/policy.json"),
        ],
    );
    git(root, &["commit", "-q", "-m", "chore: link-mode policy"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(root, &["checkout", "-q", "-f", "task/x"]);
    let out = exec_guard(root, EVERYDAY, false);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("is not a regular file"),
        "{out:?}"
    );
}

#[cfg(unix)]
use super::drain_pipe::drain_pipe;

/// [`exec_guard`], failing the test if the hook has not answered within a
/// deadline instead of waiting on it.
#[cfg(unix)]
fn exec_guard_within(root: &Path, command: &str) -> Output {
    use std::io::Write as _;
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "cwd": root,
    });
    let mut child = codeflow()
        .args(["hook", "exec-guard", "--contract", "3"])
        .current_dir(root)
        .env_remove("CLAUDE_PROJECT_DIR")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let stdout = drain_pipe(child.stdout.take());
    let stderr = drain_pipe(child.stderr.take());
    // Only a hang takes a minute. A guard that waits on the input refuses at
    // its own deadline, which its text tells apart from a real answer.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let out = Output {
                status,
                stdout: stdout.join().unwrap(),
                stderr: stderr.join().unwrap(),
            };
            assert!(
                !String::from_utf8_lossy(&out.stderr).contains("reached no decision"),
                "the hook waited on the input: {out:?}"
            );
            return out;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("the hook did not answer within a minute");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// SEC01-3: a fifo as the working policy or as the repository's
/// configuration, and an oversized working policy, refuse promptly.
#[cfg(unix)]
#[test]
fn unreadable_settings_shapes_refuse_promptly() {
    let fifo = |path: &Path| {
        let _ = std::fs::remove_file(path);
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    };
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    fifo(&dir.path().join(".codeflow/policy.json"));
    let out = exec_guard_within(dir.path(), "true");
    assert_eq!(out.status.code(), Some(2), "policy fifo: {out:?}");

    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    fifo(&dir.path().join(".git/config"));
    let out = exec_guard_within(dir.path(), "true");
    assert_eq!(out.status.code(), Some(2), "config fifo: {out:?}");

    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    let mut big = String::from(r#"{"git":{"protected_branches":["main"]},"pad":""#);
    big.push_str(&"x".repeat(5 * 1024 * 1024));
    big.push_str("\"}");
    write_policy(dir.path(), &big);
    let out = exec_guard_within(dir.path(), "true");
    assert_eq!(out.status.code(), Some(2), "oversized policy: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("larger than"),
        "{out:?}"
    );
}

/// Grok review 01, finding 1: a command body Git runs from its own options
/// (`git rebase -x`) is judged under the call's rule. Under the strict
/// default both bodies refuse with the strict rule's finding; under relaxed
/// the line's rule allows the first, as it allows the same line typed
/// directly, and a marked retry keeps it strict.
#[test]
fn git_operand_bodies_take_the_rule_of_the_call() {
    const ASSIGNED: &str = "git rebase -x 'D=./build; rm -rf $D' HEAD~1";
    const DIRECTORY: &str = r#"git rebase -x 'cd ~ && cd "$p"' HEAD~1"#;
    let strict = tempfile::tempdir().unwrap();
    published(strict.path(), DEFAULT);
    for command in [ASSIGNED, DIRECTORY] {
        let out = exec_guard(strict.path(), command, false);
        assert_eq!(out.status.code(), Some(2), "{command}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("policy rule security.text_guard (block)"),
            "{command}: {out:?}"
        );
    }
    let relaxed = tempfile::tempdir().unwrap();
    published(relaxed.path(), RELAXED);
    let retried = exec_guard(relaxed.path(), ASSIGNED, true);
    assert_eq!(retried.status.code(), Some(2), "{retried:?}");
    if !cfg!(windows) {
        let out = exec_guard(relaxed.path(), ASSIGNED, false);
        assert!(out.status.success(), "{out:?}");
    }
}

/// TSK-1375: a deletion in any reading of text a shell may read more than
/// one way is refused by the built exec guard under
/// `security.dangerous_commands`, on the default rule and under relaxed,
/// and real arithmetic stays allowed by the line's rules. The text is
/// judged and never run.
#[test]
fn a_deletion_in_any_reading_of_ambiguous_text_refuses() {
    const REFUSED: &[&str] = &[
        "((rm -rf ~) )",
        "true && ((rm -rf ~))",
        "X=$((rm -rf ~) )",
        "X=$((echo /) ); rm -rf \"$X\"",
    ];
    const ALLOWED: &[&str] = &[
        "i=0; while (( i < 3 )); do i=$((i + 1)); done; rm -rf ./build",
        "(( n % 2 == 0 )) && echo even",
    ];
    for policy in [DEFAULT, RELAXED] {
        let dir = tempfile::tempdir().unwrap();
        published(dir.path(), policy);
        for line in REFUSED {
            let out = exec_guard(dir.path(), line, false);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(2), "{line}: {stderr}");
            assert!(
                stderr.contains("security.dangerous_commands"),
                "{line}: {stderr}"
            );
        }
        for line in ALLOWED {
            let out = exec_guard(dir.path(), line, false);
            assert!(super::line_allows(&out), "{line}: {out:?}");
        }
        // git-guard judges what reaches the repository's own files, here
        // its Git directory, in either reading.
        for line in ["((rm -rf .git) )", "X=$((rm -rf .git) )"] {
            let out = run_with_stdin(
                codeflow()
                    .args(["hook", "git-guard"])
                    .current_dir(dir.path())
                    .env_remove("CLAUDE_PROJECT_DIR"),
                &super::guard_payload(line, dir.path()),
            );
            assert_eq!(out.status.code(), Some(2), "git-guard {line}: {out:?}");
        }
    }
}
