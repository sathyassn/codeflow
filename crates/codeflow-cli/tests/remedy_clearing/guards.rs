//! Session guards and git hooks: each guard finding, and the printed
//! step taken through the same guard.
//!
//! A guard judges a command the agent proposes. Its step is either a change
//! to what the guard reads (the policy, a git alias), after which the same
//! command passes, or a different command, which the guard passes and the
//! fixture then runs to show it does what the refused one was for.

use std::io::Write as _;
use std::process::Stdio;

use super::*;

/// `codeflow hook <which>` on a Claude Code `PreToolUse` Bash payload for
/// `shell`, run from `root`.
fn guard(root: &Path, which: &str, shell: &str) -> String {
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": {"command": shell},
        "cwd": root,
    })
    .to_string();
    hook_with_stdin(root, &["hook", which], payload.as_bytes())
}

/// Run `codeflow <args>` in `root` with `input` on stdin; what it prints.
fn hook_with_stdin(root: &Path, args: &[&str], input: &[u8]) -> String {
    let mut hook = command(exe().to_str().unwrap(), root);
    hook.args(args);
    text(&fed(hook, input))
}

/// `codeflow hook edit-guard` on a native edit of `root` by `tool`, with a
/// home of its own: the guard inspects the harness settings in the home, and
/// the developer's may be out of reach (TSK-1621).
fn edit_guard(root: &Path, tool: &str, tool_input: &serde_json::Value) -> Output {
    let payload = serde_json::json!({
        "tool_name": tool,
        "tool_input": tool_input,
        "cwd": root,
    })
    .to_string();
    let mut hook = command(exe().to_str().unwrap(), root);
    hook.args(["hook", "edit-guard"])
        .env("HOME", home())
        .env("USERPROFILE", home());
    fed(hook, payload.as_bytes())
}

/// Run `hook` with `input` on stdin; its whole output, the exit status
/// included.
fn fed(mut hook: Command, input: &[u8]) -> Output {
    let mut child = hook
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// The guard passes `shell` without a finding.
fn assert_passes(root: &Path, which: &str, shell: &str) {
    let out = guard(root, which, shell);
    assert!(
        !out.contains("BLOCKED") && !out.contains("warning") && !out.contains("note:"),
        "the guard still has a finding for `{shell}`:\n{out}"
    );
}

#[cfg(unix)]
#[test]
fn clears_secret_selection() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    write(root, "src/public.txt", "token\n");
    std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();
    let printed = refused(
        root,
        "exec-guard",
        "cp -r loop out",
        "security.secret_reads",
        "SECRET_SELECTION",
    );
    assert!(printed.contains("narrow the search roots"));
    assert_passes(root, "exec-guard", "cp -r src out");
    let output = run("cp", root, &["-r", "src", "out"]);
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(read(root, "out/public.txt"), "token\n");
}

/// TSK-1752: `grep` and `git grep` refusals under `security.secret_reads`
/// and `security.text_guard` print `GREP_SEARCH` (naming the Grep tool and
/// single-quoted literal paths), and the printed single-quoted `git grep`
/// command passes `exec-guard` and runs cleanly.
#[test]
fn clears_grep_search() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    write(root, "src/public.txt", "token\n");
    commit_all(root, "chore: add searchable fixture");

    // 1. `security.secret_reads` refusal on `git grep` pathspec magic.
    let reads_printed = refused(
        root,
        "exec-guard",
        "git grep token -- ':(exclude)src'",
        "security.secret_reads",
        "GREP_SEARCH",
    );
    assert!(reads_printed.contains("Grep tool"), "{reads_printed}");
    assert!(reads_printed.contains("single-quoted"), "{reads_printed}");

    // 2. `security.text_guard` strict refusals on `grep` and `git grep` with
    // run-time expansions name `GREP_SEARCH`, not `INTERPRETER_ARGUMENT`.
    let text_printed = refused(
        root,
        "exec-guard",
        "grep -rn \"$PAT\" src",
        "security.text_guard",
        "GREP_SEARCH",
    );
    assert!(text_printed.contains("Grep tool"), "{text_printed}");
    assert!(text_printed.contains("single-quoted"), "{text_printed}");
    assert!(
        !text_printed.contains("an interpreter can write"),
        "{text_printed}"
    );
    let git_grep_printed = refused(
        root,
        "exec-guard",
        "git grep \"$PAT\"",
        "security.text_guard",
        "GREP_SEARCH",
    );
    assert!(
        !git_grep_printed.contains("an interpreter can write"),
        "{git_grep_printed}"
    );

    // 3. The printed single-quoted `git grep` route passes `exec-guard`
    // and finds the fixture line.
    let step = printed_command(&text_printed, "GREP_SEARCH", None)
        .replace("<pattern>", "token")
        .replace("<path>", "src");
    assert_passes(root, "exec-guard", &step);
    let output = run("git", root, &["grep", "token", "--", "src"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        String::from_utf8(output.stdout).unwrap().contains("token"),
        "expected git grep match"
    );
}

/// TSK-1752 journey: read-only `flock --version` and `flock --help` pass both
/// `codeflow hook exec-guard` and `codeflow hook git-guard`, while `flock`
/// with a lock file or inner command stays blocked under
/// `git.agent_push_refused_branches`.
#[test]
fn flock_readonly_info_passes_both_hook_guards_while_inner_commands_refuse() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    for ok in ["flock --version", "flock --help"] {
        assert_passes(root, "exec-guard", ok);
        assert_passes(root, "git-guard", ok);
    }
    for blocked in [
        "flock /tmp/lock git push origin main",
        "flock --version git push origin main",
        "flock -c 'git push origin main' /tmp/lock",
    ] {
        let exec_out = guard(root, "exec-guard", blocked);
        assert!(
            exec_out.contains("git.agent_push_refused_branches"),
            "exec-guard must block `{blocked}`: {exec_out}"
        );
        let git_out = guard(root, "git-guard", blocked);
        assert!(
            git_out.contains("git.agent_push_refused_branches"),
            "git-guard must block `{blocked}`: {git_out}"
        );
    }
}

/// TSK-1490: a build tool setting that names a program refuses on the
/// command line; set in the project's committed configuration, as the step
/// says, the same build passes.
#[test]
fn clears_option_language() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    let printed = refused(
        root,
        "exec-guard",
        "cargo --config target.x.runner=y build",
        "git.hook_integrity",
        "OPTION_LANGUAGE",
    );
    assert!(printed.contains(".cargo/config.toml"), "{printed}");
    write(root, ".cargo/config.toml", "[target.x]\nrunner = \"y\"\n");
    assert_passes(root, "exec-guard", "cargo build");
}

/// The block a guard prints for `bad`, checked against the row.
fn refused(root: &Path, which: &str, bad: &str, finding: &str, row: &str) -> String {
    let out = guard(root, which, bad);
    let printed = block(&out, finding).to_string();
    assert_prints_row(&printed, row);
    printed
}

fn head(root: &Path, rev: &str) -> String {
    String::from_utf8(run("git", root, &["rev-parse", rev]).stdout)
        .unwrap()
        .trim()
        .to_string()
}

/// A plain repository on `feat/x` with one commit of work, and a bare
/// destination `origin` holding `main` and `feat/x`.
fn with_origin() -> tempfile::TempDir {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    commit(root, "x.txt", "feat: add x");
    // Scratch clones and state live beside the work, outside its status.
    write(root, ".git/info/exclude", ".dest.git/\n.other/\n");
    let dest = root.join(".dest.git");
    git(
        root,
        &["init", "-q", "--bare", "-b", "main", dest.to_str().unwrap()],
    );
    git(root, &["remote", "add", "origin", dest.to_str().unwrap()]);
    git(root, &["push", "-q", "origin", "main", "feat/x"]);
    git(root, &["fetch", "-q", "origin"]);
    // TSK-1077: the remote's default branch is the policy authority; a
    // fetch records it on git 2.48 or later, so set it on every version.
    git(root, &["remote", "set-head", "origin", "main"]);
    dir
}

/// Model the operator's policy landing, rather than a session-local edit.
fn land_policy(root: &Path) {
    git(root, &["add", ".codeflow/policy.json"]);
    git(root, &["commit", "-qm", "chore: land policy decision"]);
    if !String::from_utf8(run("git", root, &["remote"]).stdout)
        .unwrap()
        .trim()
        .is_empty()
    {
        git(root, &["push", "-q", "origin", "HEAD:main"]);
        git(root, &["fetch", "-q", "origin"]);
    }
}

#[test]
fn clears_protected_branch() {
    let dir = with_origin();
    let root = dir.path();
    let printed = refused(
        root,
        "git-guard",
        "git push origin feat/x:main",
        "git.push_to_protected",
        "PROTECTED_BRANCH",
    );
    let step = printed_command(&printed, "PROTECTED_BRANCH", None);
    let landing = step
        .replace("<branch>", "feat/x")
        .replace("<target>", "main");
    write(
        root,
        ".codeflow/test-config.json",
        r#"{"schema_version":"1.0","targets":[{"name":"landed-feature","runner":"custom","modes":{"full":{"command":"git ls-files --error-unmatch x.txt"}}}]}"#,
    );
    assert_passes(root, "git-guard", &landing);
    run_printed(root, &landing, &[], &[]);
    assert_eq!(head(root, "main"), head(root, "feat/x"), "the work landed");
}

#[test]
fn clears_root_checkout_commit() {
    // A commit at the root checkout on a feature branch (TSK-165): the
    // printed `git switch <root>` puts the root back on its root branch,
    // where the rule has no finding.
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    prove(
        "ROOT_CHECKOUT_COMMIT",
        "git.root_checkout_commits",
        || guard(root, "git-guard", "git commit -m \"feat: add x\""),
        |printed| {
            assert!(printed.contains("on 'feat/x'"), "{printed}");
            let step = printed_command(printed, "ROOT_CHECKOUT_COMMIT", None);
            assert_eq!(step, "git switch main");
            run_printed(root, &step, &[], &[]);
        },
    );
}

#[test]
fn clears_protected_delete() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    prove(
        "PROTECTED_DELETE",
        "git.delete_protected",
        || guard(root, "git-guard", "git branch -D main"),
        |printed| {
            assert!(printed.contains("git.protected_branches"), "{printed}");
            write(
                root,
                ".codeflow/policy.json",
                r#"{"git": {"protected_branches": ["master"]}}"#,
            );
            land_policy(root);
        },
    );
    git(root, &["branch", "-D", "main"]);
}

#[test]
fn clears_protected_rewrite() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    git(root, &["switch", "-q", "main"]);
    commit(root, "mistake.txt", "feat: add a mistake");
    let mistake = head(root, "HEAD");
    let printed = refused(
        root,
        "git-guard",
        "git reset --hard HEAD~1",
        "git.hard_reset_protected",
        "PROTECTED_REWRITE",
    );
    let step = printed_command(&printed, "PROTECTED_REWRITE", None);
    // The revert goes on its own branch in its own worktree, which lands
    // like any other work; the root checkout stays on main (TSK-165).
    git(
        root,
        &["worktree", "add", "-q", ".worktrees/undo", "-b", "fix/undo"],
    );
    let undo = format!(
        "git -C .worktrees/undo {} --no-edit HEAD",
        step.trim_start_matches("git ")
    );
    assert_passes(root, "git-guard", &undo);
    let worktree = root.join(".worktrees/undo");
    run_printed(&worktree, &step, &[], &["--no-edit", "HEAD"]);
    assert_eq!(head(root, "main"), mistake, "main keeps its history");
    assert!(
        !worktree.join("mistake.txt").exists(),
        "the revert undid it"
    );
}

#[test]
fn clears_remote_tracking_ref() {
    let dir = with_origin();
    let root = dir.path();
    let printed = refused(
        root,
        "git-guard",
        "git update-ref refs/remotes/origin/main HEAD",
        "git.local_ref_protection",
        "REMOTE_TRACKING_REF",
    );
    let step = printed_command(&printed, "REMOTE_TRACKING_REF", None);
    let fetch = format!("{step} origin");
    assert_passes(root, "git-guard", &fetch);
    // The destination moves on; the fetch, not a hand-set ref, follows it.
    let dest = root.join(".dest.git");
    git(root, &["push", "-q", "origin", "feat/x:main"]);
    run_printed(root, &step, &[], &["-q", "origin"]);
    assert_eq!(
        head(root, "refs/remotes/origin/main"),
        String::from_utf8(run("git", &dest, &["rev-parse", "main"]).stdout)
            .unwrap()
            .trim()
    );
}

#[test]
fn clears_force_push() {
    let dir = with_origin();
    let root = dir.path();
    write(
        root,
        ".codeflow/policy.json",
        // The fixture pulls at its root checkout on feat/x; the
        // root-checkout rule (TSK-165) has its own proof, so it is off here.
        r#"{"git": {"force_push_unprotected": "block", "root_checkout_commits": "off"}}"#,
    );
    git(
        root,
        &["commit", "-q", "-am", "chore: restrict force pushes"],
    );
    git(root, &["push", "-q", "origin", "feat/x", "feat/x:main"]);
    git(root, &["fetch", "-q", "origin"]);
    // Someone else's commit reached the destination's feat/x.
    let other = root.join(".other");
    codeflow_fixture::clone(
        root,
        root.join(".dest.git").to_str().unwrap(),
        other.to_str().unwrap(),
    )
    .branch("feat/x")
    .env("GIT_CONFIG_GLOBAL", "/dev/null")
    .env("GIT_CONFIG_SYSTEM", "/dev/null")
    .run();
    commit(&other, "o.txt", "feat: add o");
    git(&other, &["push", "-q", "origin", "feat/x"]);
    commit(root, "y.txt", "feat: add y");
    let printed = refused(
        root,
        "git-guard",
        "git push --force origin feat/x",
        "git.force_push_unprotected",
        "FORCE_PUSH",
    );
    let step = printed_command(&printed, "FORCE_PUSH", None);
    let pull = format!("{step} origin feat/x");
    assert_passes(root, "git-guard", &pull);
    assert_passes(root, "git-guard", "git push origin feat/x");
    run_printed(root, &step, &[], &["-q", "origin", "feat/x"]);
    git(root, &["push", "-q", "origin", "feat/x"]);
    assert!(root.join("o.txt").exists(), "the other commit is kept");
}

#[test]
fn clears_pr_merge_protected() {
    let dir = with_origin();
    let root = dir.path();
    prove(
        "PR_MERGE_PROTECTED",
        "git.pr_merge_to_protected",
        || guard(root, "git-guard", "gh pr merge 1"),
        |printed| {
            assert!(printed.contains(".codeflow/policy.json"), "{printed}");
            // The explicit sanction the text names; a human merge needs none.
            write(
                root,
                ".codeflow/policy.json",
                r#"{"git": {"pr_merge_to_protected": "allow"}}"#,
            );
            land_policy(root);
        },
    );
}

#[test]
fn clears_hook_integrity() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    let printed = refused(
        &root,
        "git-guard",
        "rm .codeflow/policy.json",
        "git.hook_integrity",
        "HOOK_INTEGRITY",
    );
    let step = printed_command(&printed, "HOOK_INTEGRITY", None);
    assert_passes(&root, "git-guard", &step);
    run_printed(&root, &step, &[], &[]);
}

/// TSK-302: the interpreter argument refusal names the read route, which
/// passes, and the update step, which runs.
#[test]
fn clears_interpreter_argument() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    let printed = refused(
        &root,
        "exec-guard",
        "python3 tool.py .codeflow/policy.json",
        "git.hook_integrity",
        "INTERPRETER_ARGUMENT",
    );
    assert!(
        printed.contains("redirect it into the interpreter's stdin"),
        "{printed}"
    );
    assert_passes(
        &root,
        "exec-guard",
        "python3 tool.py < .codeflow/policy.json",
    );
    // The edit tool is named for ordinary files and ruled out for this one.
    assert!(
        printed.contains("to change an ordinary source file, use your file-edit tool")
            && printed.contains("enforcement files never change through the edit tool"),
        "{printed}"
    );
    let step = printed_command(&printed, "INTERPRETER_ARGUMENT", None);
    assert_passes(&root, "exec-guard", &step);
    run_printed(&root, &step, &[], &[]);
}

/// TSK-1621: a script that changes seven ordinary files, one of them named
/// like a Git file, is refused with the edit tool named before the fetch
/// route. With a protected file among the seven, or a target that comes in
/// at run time, it stays refused, and `edit-guard` refuses the protected
/// file too.
#[test]
fn a_script_over_ordinary_files_names_the_edit_tool_before_the_fetch() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    let six = "docs/a.md docs/b.md docs/c.md docs/d.md docs/e.md docs/f.md";
    let script = |seventh: &str| {
        let list = six.replace(' ', "', '");
        format!(
            "python3 - <<'PY'\nfrom pathlib import Path\nfor name in ['{list}', '{seventh}']:\n    \
             p = Path(name)\n    p.write_text(p.read_text().replace('old', 'new'))\nPY"
        )
    };
    let edit = catalogued("SOURCE_FILE_EDIT").step.named();
    let fetch = "use the configured remote's ordinary fetch";
    for line in [
        format!("{}\ngit diff --stat", script("config")),
        format!("python3 tool.py {six} \"$X/config\""),
    ] {
        let out = guard(&root, "exec-guard", &line);
        let printed = block(&out, "git.hook_integrity");
        let (edit, fetch) = (printed.find(edit), printed.find(fetch));
        assert!(
            edit.is_some() && fetch.is_some() && edit < fetch,
            "{line}: {out}"
        );
        assert!(
            printed.contains("enforcement files never change through the edit tool"),
            "{line}: {out}"
        );
    }
    for protected in [
        ".git/config",
        ".codeflow/policy.json",
        ".codeflow/git-hooks/pre-commit",
        ".github/workflows/codeflow-ci.yml",
    ] {
        let line = script(protected);
        let out = guard(&root, "exec-guard", &line);
        assert!(out.contains("BLOCKED"), "{line}: {out}");
        let input = serde_json::json!({"file_path": root.join(protected), "content": "x"});
        let native = edit_guard(&root, "Write", &input);
        assert_eq!(native.status.code(), Some(2), "{}", text(&native));
        assert!(text(&native).contains("BLOCKED"), "{}", text(&native));
    }
    let at_run_time = format!("python3 tool.py {six} \"$X\"");
    let out = guard(&root, "exec-guard", &at_run_time);
    assert!(out.contains("BLOCKED"), "{at_run_time}: {out}");
}

/// TSK-1621: a line that copies a folder and then runs a build of the copy
/// is refused by several rules, and every refusal of both guards names the
/// same one way: separate calls. The guards pass each call, which the test
/// then runs. A line with a pipe, one that writes an enforcement file and
/// one that takes its target at run time stay refused without that way.
#[cfg(unix)]
#[test]
fn clears_copy_then_run() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    write(&root, "web/build.sh", "echo built\n");
    let row = catalogued("COPY_THEN_RUN");
    for line in [
        "cp -R web copy && git -C copy status && sh copy/build.sh",
        "cp -R web copy && sh copy/build.sh",
        "cp -R web copy && cd copy && sh build.sh",
    ] {
        for which in ["git-guard", "exec-guard"] {
            let out = guard(&root, which, line);
            assert!(out.contains("BLOCKED"), "{which}: {line}: {out}");
            for sanctioned in out.lines().filter(|text| text.contains("sanctioned: ")) {
                assert!(sanctioned.ends_with(row.text), "{which}: {line}: {out}");
            }
        }
    }
    for line in [
        "cp -R web copy && sh copy/build.sh | tail -5",
        "cp web/build.sh .codeflow/git-hooks/pre-commit && sh .codeflow/git-hooks/pre-commit",
        "cp -R web \"$D\" && sh \"$D/build.sh\"",
    ] {
        let both = ["git-guard", "exec-guard"].map(|which| guard(&root, which, line));
        assert!(both.concat().contains("BLOCKED"), "{line}: {both:?}");
        assert!(!both.concat().contains(row.text), "{line}: {both:?}");
    }
    for call in [
        "cp -R web copy",
        "git -C copy status && sh copy/build.sh",
        "sh copy/build.sh",
        "cd copy && sh build.sh",
    ] {
        assert_passes(&root, "git-guard", call);
        assert_passes(&root, "exec-guard", call);
        assert!(run("sh", &root, &["-c", call]).status.success(), "{call}");
    }
    assert_eq!(read(&root, "copy/build.sh"), "echo built\n");
}

/// TSK-1621: a folder below the copy need not exist after the copy, so the
/// refusal names the second call only if the copy ended without an error and
/// the folder is there.
#[cfg(unix)]
#[test]
fn a_folder_the_copy_does_not_make_is_named_as_a_condition() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    write(&root, "web/build.sh", "echo built\n");
    let line = "cp -R web copy && git -C copy/missing status";
    let out = guard(&root, "git-guard", line);
    assert!(out.contains("BLOCKED"), "{out}");
    assert!(
        out.contains(
            "only if it ended without an error and the file or folder the rest names is there, run \
             the rest in a second call with literal paths; otherwise repair that first"
        ),
        "{out}"
    );
    assert_passes(&root, "git-guard", "cp -R web copy");
    assert!(run("cp", &root, &["-R", "web", "copy"]).status.success());
    assert!(!root.join("copy/missing").exists());
    let out = guard(&root, "git-guard", "git -C copy/missing status");
    assert!(out.contains("BLOCKED"), "{out}");
}

/// Both guards refuse `new` and name separate calls. They refuse `old` too,
/// without that way.
#[cfg(unix)]
fn only_the_first_names_separate_calls(new: &str, old: &str) {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    write(&root, "web/build.sh", "echo built\n");
    write(&root, "docs/build.sh", "echo built\n");
    let row = catalogued("COPY_THEN_RUN");
    for (line, named) in [(new, true), (old, false)] {
        let both = ["git-guard", "exec-guard"].map(|which| guard(&root, which, line));
        assert!(both.concat().contains("BLOCKED"), "{line}: {both:?}");
        assert_eq!(both.concat().contains(row.text), named, "{line}: {both:?}");
    }
}

/// TSK-1621: with a second copy on the line, the copy alone and the rest in
/// one call would be refused again, so the old words stay.
#[cfg(unix)]
#[test]
fn a_second_copy_keeps_the_old_words() {
    only_the_first_names_separate_calls(
        "cp -R web copy && sh copy/build.sh",
        "cp -R web copy && cp -R docs second && sh second/build.sh",
    );
}

/// TSK-1621: a missing folder that only ends like the copy's folder is
/// another folder, so the old words stay.
#[cfg(unix)]
#[test]
fn a_missing_folder_elsewhere_keeps_the_old_words() {
    only_the_first_names_separate_calls(
        "cp -R web copy && git -C copy status",
        "cp -R web copy && git -C nested/copy status",
    );
}

/// TSK-1621: a program the guard cannot read is refused with the edit tool
/// as the way to change an ordinary file. `edit-guard` allows that edit,
/// which the test then makes, and refuses the same edit of an enforcement
/// file.
#[test]
fn clears_source_file_edit() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    write(&root, "src/app.py", "print(1)\n");
    let edit = |file: &str| {
        let input = serde_json::json!({
            "file_path": root.join(file),
            "old_string": "1",
            "new_string": "2",
        });
        edit_guard(&root, "Edit", &input)
    };
    for line in [
        "cat > \"$TMPDIR/edit.py\" <<'PY'\nprint(1)\nPY\npython3 \"$TMPDIR/edit.py\"",
        "cat > src/edit.py <<'PY'\nprint(1)\nPY\npython3 src/edit.py",
    ] {
        refused(
            &root,
            "exec-guard",
            line,
            "git.hook_integrity",
            "INTERPRETER_ARGUMENT",
        );
        let printed = refused(
            &root,
            "exec-guard",
            line,
            "security.secret_reads",
            "SOURCE_FILE_EDIT",
        );
        let step = catalogued("SOURCE_FILE_EDIT").step.named();
        assert!(printed.contains(step), "{printed}");
    }
    // The printed step: the guard allows the edit and says nothing, and the
    // edit then changes the file.
    let ordinary = edit("src/app.py");
    assert_eq!(ordinary.status.code(), Some(0), "{}", text(&ordinary));
    assert_eq!(text(&ordinary), "");
    let changed = read(&root, "src/app.py").replace('1', "2");
    write(&root, "src/app.py", &changed);
    assert_eq!(read(&root, "src/app.py"), "print(2)\n");
    // A hook that could not judge also exits 2, so the finding is read too.
    let protected = edit(".codeflow/policy.json");
    let printed = text(&protected);
    assert_eq!(protected.status.code(), Some(2), "{printed}");
    assert_prints_row(block(&printed, "git.hook_integrity"), "HOOK_INTEGRITY");
    assert!(
        printed.contains("file edit targets the enforcement path"),
        "{printed}"
    );
}

/// TSK-1621: a heredoc that only writes program text is refused with the
/// Write or Edit tool named. `edit-guard` allows that write, which the test
/// then makes. A line that also runs the file, or writes an enforcement
/// file, is refused without that step, and `edit-guard` refuses the
/// enforcement file too.
#[test]
fn clears_text_file_write() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    write(&root, "src/app.py", "print(1)\n");
    let step = catalogued("TEXT_FILE_WRITE").step.named();
    let body = "true; sudo id\n";
    let native = |file: &str| {
        let input = serde_json::json!({"file_path": root.join(file), "content": body});
        edit_guard(&root, "Write", &input)
    };
    let only_writes = format!("cat > src/run.sh <<'EOF'\n{body}EOF");
    let printed = refused(
        &root,
        "exec-guard",
        &only_writes,
        "security.privilege_escalation",
        "TEXT_FILE_WRITE",
    );
    assert!(printed.contains(step), "{printed}");
    // The rule's own way out is still printed.
    assert!(
        printed.contains("privilege escalation needs applicable operator authority"),
        "{printed}"
    );
    for line in [
        format!("{only_writes}\nsh src/run.sh"),
        format!("cat > .codeflow/policy.json <<'EOF'\n{body}EOF"),
    ] {
        let out = guard(&root, "exec-guard", &line);
        assert!(out.contains("BLOCKED"), "{line}: {out}");
        assert!(!out.contains(step), "{line}: {out}");
    }
    // The printed step: the guard allows the write and says nothing, and the
    // write then makes the file.
    let ordinary = native("src/run.sh");
    assert_eq!(ordinary.status.code(), Some(0), "{}", text(&ordinary));
    assert_eq!(text(&ordinary), "");
    write(&root, "src/run.sh", body);
    assert_eq!(read(&root, "src/run.sh"), body);
    // A hook that could not judge also exits 2, so the finding is read too.
    let protected = native(".codeflow/policy.json");
    let printed = text(&protected);
    assert_eq!(protected.status.code(), Some(2), "{printed}");
    assert_prints_row(block(&printed, "git.hook_integrity"), "HOOK_INTEGRITY");
}

/// Each of `lines` is refused by `exec-guard`, and none of the refusals
/// names the Write or Edit tool.
fn assert_no_write_tool_named(lines: &[String]) {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    write(&root, "src/app.py", "print(1)\n");
    let step = catalogued("TEXT_FILE_WRITE").step.named();
    let mut named = Vec::new();
    for line in lines {
        let out = guard(&root, "exec-guard", line);
        assert!(out.contains("BLOCKED"), "{line}: {out}");
        if out.contains(step) {
            named.push(line);
        }
    }
    assert!(named.is_empty(), "the write tool is named for {named:#?}");
}

/// TSK-1621: a call that carries a write for another program to run does
/// more than write, so its refusal never says it only writes text. The write
/// is carried in an option, launched by Git from a variable, or run by a Git
/// call.
#[test]
fn a_carried_write_names_no_write_tool() {
    let carried = |text: &str| {
        [
            "flock src/lock -c \"@WRITE@\"",
            "rsync -e \"@WRITE@\" src/app.py host:app.py",
            "tar -cf src/a.tar --checkpoint-action=exec=\"@WRITE@\" src/app.py",
            "GIT_PAGER=\"@WRITE@\" git log",
            "GIT_EXTERNAL_DIFF=\"@WRITE@\" git diff",
            "git -c core.pager=\"@WRITE@\" log",
            "git -c alias.x=\"!@WRITE@\" x",
            "git rebase --exec \"@WRITE@\" HEAD",
        ]
        .map(|line| line.replace("@WRITE@", &format!("cat > src/run.sh <<'EOF'\n{text}\nEOF")))
    };
    let lines: Vec<String> = ["true; sudo id", "rm -rf /"]
        .into_iter()
        .flat_map(carried)
        .collect();
    assert_no_write_tool_named(&lines);
}

/// TSK-1621: an append adds to a file, and the Write tool would replace what
/// the file holds, so the refusal of an append keeps its own words.
#[test]
fn an_append_names_no_write_tool() {
    assert_no_write_tool_named(&[
        "cat >> src/app.py <<'EOF'\ntrue; sudo id\nEOF".to_string(),
        "cat <<'EOF' >> src/app.py\ntrue; sudo id\nEOF".to_string(),
        "cat >> src/new.py <<'EOF'\ntrue; sudo id\nEOF".to_string(),
    ]);
}

#[test]
fn clears_worktree_delete() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    git(
        root,
        &["worktree", "add", "-q", ".worktrees/w", "-b", "feat/w"],
    );
    prove(
        "WORKTREE_DELETE",
        "git.hook_integrity",
        || guard(root, "git-guard", "rm -rf .worktrees"),
        |printed| {
            let step = printed_command(printed, "WORKTREE_DELETE", None);
            let fills = [("<path>", ".worktrees/w")];
            assert_passes(root, "git-guard", &step.replace("<path>", ".worktrees/w"));
            run_printed(root, &step, &fills, &[]);
        },
    );
    assert!(!root.join(".worktrees/w").exists());
}

#[test]
fn clears_other_checkout_write() {
    let dir = ci_repo(r#"{"git":{"other_checkout_writes":"block"}}"#);
    let root = dir.path();
    git(
        root,
        &["worktree", "add", "-q", ".worktrees/w", "-b", "feat/w"],
    );
    let linked = root.join(".worktrees/w");
    let edit = |cwd: &Path| {
        let payload = serde_json::json!({
            "tool_name": "Write",
            "tool_input": {"file_path": linked.join("seed.txt"), "content": "x"},
            "cwd": cwd,
        })
        .to_string();
        hook_with_stdin(cwd, &["hook", "edit-guard"], payload.as_bytes())
    };
    let before = edit(root);
    let printed = block(&before, "git.other_checkout_writes").to_string();
    assert_prints_row(&printed, "OTHER_CHECKOUT_WRITE");
    let step = printed_command(&printed, "OTHER_CHECKOUT_WRITE", None);
    assert_passes(root, "git-guard", &step);
    assert!(run_printed(root, &step, &[], &[]).contains("feat/w"));
    // The session the remedy names, in the folder it names.
    let after = edit(&linked);
    assert!(!after.contains("git.other_checkout_writes"), "{after}");
}

/// As shipped the rule warns, also on a worktree it cannot read; dropping
/// the record of the folder that is gone clears it.
#[test]
fn clears_other_checkout_unread() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    let elsewhere = ci_repo(DEFAULTS);
    let shell = elsewhere.path();
    git(
        root,
        &["worktree", "add", "-q", ".worktrees/w", "-b", "feat/w"],
    );
    std::fs::write(root.join(".git/worktrees/w/gitdir"), "nowhere\n").unwrap();
    // The session started in `root`; its shell has moved, so no other rule
    // reads the broken record first.
    let edit = || {
        let payload = serde_json::json!({
            "tool_name": "Write",
            "tool_input": {"file_path": shell.join("seed.txt"), "content": "x"},
            "cwd": shell,
        })
        .to_string();
        let mut hook = command(exe().to_str().unwrap(), shell);
        hook.args(["hook", "edit-guard", "--contract", "3"])
            .env("HOME", home())
            .env("USERPROFILE", home())
            .env("CLAUDE_PROJECT_DIR", root);
        text(&fed(hook, payload.as_bytes()))
    };
    let before = edit();
    let printed = block(&before, "git.other_checkout_writes").to_string();
    assert_prints_row(&printed, "OTHER_CHECKOUT_UNREAD");
    git(root, &["worktree", "prune"]);
    let after = edit();
    assert!(!after.contains("git.other_checkout_writes"), "{after}");
}

#[test]
fn clears_guard_unclassifiable() {
    let dir = with_origin();
    let root = dir.path();
    let printed = refused(
        root,
        "git-guard",
        "git push origin $(git branch --show-current)",
        "command unresolved",
        "GUARD_UNCLASSIFIABLE",
    );
    assert!(
        printed.contains("compute a value first and pass it as a literal"),
        "{printed}"
    );
    // The value, computed first, written literally.
    let branch = String::from_utf8(run("git", root, &["branch", "--show-current"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    let literal = format!("git push origin {branch}");
    assert_passes(root, "git-guard", &literal);
    git(root, &["push", "-q", "origin", &branch]);
}

#[test]
fn clears_guard_unresolved() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    let printed = refused(
        root,
        "git-guard",
        "git -C $REPO status",
        "target unresolved",
        "GUARD_UNRESOLVED",
    );
    let step = printed_command(&printed, "GUARD_UNRESOLVED", None);
    // A bare word in a Bash command: on Windows with `/`, which Bash keeps.
    let literal = step
        .replace(
            "/path/to/repo",
            &codeflow_core::portable_path::slashed(root),
        )
        .replace('…', "status");
    assert_passes(root, "git-guard", &literal);
    run_printed(root, &literal, &[], &[]);
}

#[test]
fn clears_guard_alias() {
    let dir = with_origin();
    let root = dir.path();
    git(root, &["config", "alias.sync", "!git push origin feat/x"]);
    prove(
        "GUARD_ALIAS",
        "may be an alias the guard cannot resolve",
        || guard(root, "git-guard", "git sync"),
        |printed| {
            let step = printed_command(printed, "GUARD_ALIAS", None);
            // A git-command alias the guard can read.
            run_printed(root, &step, &[], &["alias.sync", "push origin feat/x"]);
        },
    );
    git(root, &["sync", "-q"]);
}

// The remedy's way, a kill of the session's own program by its number,
// passes the guard and ends that program. The refused line is never run;
// the only process ended is the one this test started (TSK-1830).
#[cfg(unix)]
#[test]
fn clears_process_kill() {
    let dir = ci_repo(r#"{"security":{"process_kill":"block"}}"#);
    let root = dir.path();
    let printed = refused(
        root,
        "exec-guard",
        "pkill -f cargo",
        "security.process_kill",
        "PROCESS_KILL",
    );
    assert!(printed.contains("`kill <pid>`"), "{printed}");
    let mut own = Command::new("sleep").arg("300").spawn().unwrap();
    let step = format!("kill {}", own.id());
    assert_passes(root, "exec-guard", &step);
    assert_passes(root, "git-guard", &step);
    let ran = Command::new("sh")
        .args(["-c", &step])
        .current_dir(root)
        .status()
        .unwrap();
    assert!(ran.success(), "{step}");
    assert!(!own.wait().unwrap().success(), "the program ended");
}

// The interactive lane the remedy names starts with `codeflow delegate
// init`, which native Windows refuses by design (use WSL2), so the clearing
// step exists only on Unix.
#[cfg(unix)]
#[test]
fn clears_headless_peer_run() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    let printed = refused(
        root,
        "exec-guard",
        "claude -p 'review the change'",
        "security.headless_peer_runs",
        "HEADLESS_PEER_RUN",
    );
    let step = printed_command(&printed, "HEADLESS_PEER_RUN", None);
    // The interactive lane starts with a delegate run of its own; the turn
    // itself runs in the peer's interactive CLI.
    // Its state lives outside any worktree.
    let outside = tempfile::tempdir().unwrap();
    let state = outside.path().join("run");
    let init = format!(
        "{step} init --run-id review-1 --state-dir {}",
        state.display()
    );
    assert_passes(root, "exec-guard", &init);
    run_printed(root, &init, &[], &[]);
    assert!(state.is_dir(), "the delegate run exists");
}

#[test]
fn clears_session_summary_unwritten() {
    // A file where the ledger needs a directory, and (the reviewer's round
    // 3 case) a directory where it writes its data file: each names the
    // path that failed and the repair its kind needs.
    for (blocker, is_dir, repair) in [
        (
            ".git/codeflow",
            false,
            "remove or rename the file that stands where the ledger needs a directory: ",
        ),
        (
            ".git/codeflow/ledger/sessions/sessions.jsonl",
            true,
            "remove the directory that stands where the ledger writes a file: ",
        ),
    ] {
        let dir = ci_repo(DEFAULTS);
        let root = dir.path();
        if is_dir {
            std::fs::create_dir_all(root.join(blocker)).unwrap();
        } else {
            std::fs::write(root.join(blocker), "not a directory\n").unwrap();
        }
        prove(
            "SESSION_SUMMARY_UNWRITTEN",
            "session ledger not written",
            || hook_with_stdin(root, &["hook", "session-summary"], b"{}"),
            |printed| {
                let named = printed
                    .split(repair)
                    .nth(1)
                    .and_then(|rest| rest.split("; the session ledger").next())
                    .unwrap_or_else(|| panic!("{blocker}: no repair named:\n{printed}"));
                let named = Path::new(named);
                assert!(named.ends_with(blocker), "{blocker}: {printed}");
                if is_dir {
                    std::fs::remove_dir(named).unwrap();
                } else {
                    std::fs::remove_file(named).unwrap();
                }
            },
        );
        let after = hook_with_stdin(root, &["hook", "session-summary"], b"{}");
        assert!(after.contains("recorded to"), "{blocker}: {after}");
    }
}

#[test]
fn clears_refusal_unrecorded() {
    // TSK-149: a directory where the refusals ledger writes its data file.
    // The guard still refuses; the warning names the path and its repair,
    // and after the repair the next refusal is recorded.
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    let blocker = ".git/codeflow/ledger/refusals/refusals.jsonl";
    std::fs::create_dir_all(root.join(blocker)).unwrap();
    let repair = "remove the directory that stands where the ledger writes a file: ";
    prove(
        "REFUSAL_UNRECORDED",
        "refusal not recorded",
        || guard(root, "git-guard", "git push origin main"),
        |printed| {
            let named = printed
                .split(repair)
                .nth(1)
                .and_then(|rest| rest.split("; the refusals ledger").next())
                .unwrap_or_else(|| panic!("no repair named:\n{printed}"));
            let named = Path::new(named);
            assert!(named.ends_with(blocker), "{printed}");
            std::fs::remove_dir(named).unwrap();
        },
    );
    assert!(
        read(root, blocker).contains(r#""event":"refusal""#),
        "the refusal after the repair is recorded"
    );
}

#[cfg(unix)]
#[test]
fn clears_refusal_unrecorded_behind_a_held_lock() {
    // TSK-149 review round 1: another process holds the ledger's lock past
    // the bounded wait. The guard still refuses; the warning names the lock
    // file, and once its holder ends the next refusal is recorded.
    use std::os::unix::io::AsRawFd;
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    let ledger = ".git/codeflow/ledger/refusals/refusals.jsonl";
    let lock = root.join(format!("{ledger}.lock"));
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let holder = std::fs::File::create(&lock).unwrap();
    // SAFETY: flock on a descriptor this test owns.
    assert_eq!(unsafe { libc::flock(holder.as_raw_fd(), libc::LOCK_EX) }, 0);
    let holder = std::cell::RefCell::new(Some(holder));
    let repair = "end the process that holds the lock on the ledger file, or wait for it: ";
    prove(
        "REFUSAL_UNRECORDED",
        "refusal not recorded",
        || guard(root, "git-guard", "git push origin main"),
        |printed| {
            let named = printed
                .split(repair)
                .nth(1)
                .and_then(|rest| rest.split("; the refusals ledger").next())
                .unwrap_or_else(|| panic!("no repair named:\n{printed}"));
            assert!(
                Path::new(named).ends_with(format!("{ledger}.lock")),
                "{printed}"
            );
            // The holder ends.
            holder.borrow_mut().take();
        },
    );
    assert!(read(root, ledger).contains(r#""event":"refusal""#));
}

/// Run the `.claude/settings.json` entry that wires `hook <guard>` the way
/// Claude Code does: its command in a shell, the tool payload on stdin.
fn wired_command(root: &Path, guard: &str) -> String {
    let settings: serde_json::Value =
        serde_json::from_str(&read(root, ".claude/settings.json")).unwrap();
    settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["hooks"].as_array().unwrap().iter())
        .filter_map(|hook| hook["command"].as_str())
        .find(|command| command.contains(&format!("hook {guard}")))
        .unwrap_or_else(|| panic!("no {guard} entry"))
        .to_string()
}

fn wired_guard(root: &Path, guard: &str, payload: &str) -> String {
    let wired = wired_command(root, guard);
    let mut child = command("sh", root)
        .args(["-c", &wired])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), payload.as_bytes()).unwrap();
    drop(child.stdin.take());
    text(&child.wait_with_output().unwrap())
}

#[test]
fn clears_guard_payload_malformed() {
    // TSK-147 round 3 F5: a hook entry that does not pass the harness
    // payload through is a local repair, not a release to install. Round 4:
    // that holds for an entry that sends text that is not JSON and for one
    // that sends an object whose known field has the wrong type (a string
    // `tool_input`, a numeric `tool_name`, an array `command`).
    let dir = scaffolded("--standard");
    let root = project(&dir);
    let payload = r#"{"tool_name":"Bash","tool_input":{"command":"git status"}}"#;
    let mangled = [
        "printf not-json",
        r#"printf '%s' '{"tool_name":"Bash","tool_input":"git status"}'"#,
        r#"printf '%s' '{"tool_name":5,"tool_input":{"command":"git status"}}'"#,
        r#"printf '%s' '{"tool_name":"Bash","tool_input":{"command":["git","status"]}}'"#,
    ];
    for guard in ["git-guard", "exec-guard"] {
        let settings = read(&root, ".claude/settings.json");
        let shipped = serde_json::to_string(&wired_command(&root, guard)).unwrap();
        assert!(settings.contains(&shipped), "{guard}");
        for sender in mangled {
            let entry =
                serde_json::to_string(&format!("{sender} | codeflow hook {guard}")).unwrap();
            write(
                &root,
                ".claude/settings.json",
                &settings.replace(&shipped, &entry),
            );
            prove(
                "GUARD_PAYLOAD_MALFORMED",
                "unreadable hook payload",
                || wired_guard(&root, guard, payload),
                |printed| {
                    assert!(
                        printed.contains(&format!("`codeflow hook {guard}`")),
                        "{sender}: {printed}"
                    );
                    assert!(printed.contains("`.claude/settings.json`"), "{printed}");
                    assert!(
                        !printed.contains("release"),
                        "a local repair only: {printed}"
                    );
                    // The entry passes the payload through unchanged again.
                    write(&root, ".claude/settings.json", &settings);
                },
            );
        }
    }
}

#[test]
fn clears_hook_unevaluated() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    git(&root, &["switch", "-q", "-c", "feat/x"]);
    write(&root, "x.txt", "x\n");
    git(&root, &["add", "x.txt"]);
    // A hook manager that calls the hook without git's message file.
    let finding = "cannot read the message file";
    let before = codeflow(&root, &["git-hook", "commit-msg", "MISSING_MSG"]);
    let printed = block(&before, finding).to_string();
    assert_prints_row(&printed, "HOOK_UNEVALUATED");
    assert!(
        printed.contains("MISSING_MSG"),
        "the cause is named:\n{printed}"
    );
    // The git command, rerun, hands the hook its own message file.
    let after = commit_all(&root, "feat: add x");
    assert!(!after.contains(finding), "{after}");
    assert!(!after.contains("check skipped"), "{after}");
}

#[test]
fn clears_hook_stdin_unread() {
    let dir = scaffolded("--standard");
    let root = project(&dir);
    let dest = with_destination(&root);
    write(&root, ".codeflow/test-config.json", QUICK_CONFIG);
    commit_all(&root, "chore: add a quick target");
    // A caller that hands the hook a stdin it cannot read: a directory, or
    // on Windows, which opens no directory as a file, a write-only handle.
    let finding = "could not read hook stdin";
    #[cfg(not(windows))]
    let unreadable = std::fs::File::open(&root).unwrap();
    #[cfg(windows)]
    let unreadable = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(root.parent().unwrap().join("stdin-write-only"))
        .unwrap();
    let before = text(
        &command(exe().to_str().unwrap(), &root)
            .args(["git-hook", "pre-push", "origin", dest.to_str().unwrap()])
            .stdin(Stdio::from(unreadable))
            .output()
            .unwrap(),
    );
    let printed = block(&before, finding).to_string();
    assert_prints_row(&printed, "HOOK_STDIN_UNREAD");
    let step = printed_command(&printed, "HOOK_STDIN_UNREAD", None);
    let after = run_printed(&root, &step, &[], &["-q", "origin", "HEAD"]);
    assert!(!after.contains(finding), "{after}");
}

#[test]
#[cfg(unix)]
fn clears_hook_stdin_unread_for_a_branch_name_that_is_not_utf8() {
    // The second cause the row names. Git keeps such a name in packed-refs
    // (APFS refuses it as a loose ref file, and git then cannot rename or
    // delete it there), and pre-push, which reads its refs as UTF-8, prints
    // the finding; the ref-transaction hook stays fail-closed for it
    // (dffeb9dfc).
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let dir = scaffolded("--standard");
    let root = project(&dir);
    with_destination(&root);
    write(&root, ".codeflow/test-config.json", QUICK_CONFIG);
    commit_all(&root, "chore: add a quick target");
    let old = b"refs/heads/caf\xe9";
    let mut packed = format!("{} ", head(&root, "HEAD")).into_bytes();
    packed.extend_from_slice(old);
    packed.push(b'\n');
    std::fs::write(root.join(".git/packed-refs"), &packed).unwrap();
    let git_raw = |args: &[&[u8]]| {
        text(
            &command("git", &root)
                .args(args.iter().map(|arg| OsStr::from_bytes(arg)))
                .output()
                .unwrap(),
        )
    };
    let finding = "could not read hook stdin";
    let before = git_raw(&[b"push", b"origin", old]);
    let printed = block(&before, finding).to_string();
    assert_prints_row(&printed, "HOOK_STDIN_UNREAD");
    let rename = printed
        .split('`')
        .skip(1)
        .step_by(2)
        .find(|span| span.starts_with("git branch <new> <old>"))
        .unwrap_or_else(|| panic!("no rename step printed:\n{printed}"));
    assert_eq!(rename, "git branch <new> <old>");
    // As printed: the work under a UTF-8 name, and that name pushed.
    let out = command("git", &root)
        .args([
            OsStr::new("branch"),
            OsStr::new("feat/cafe"),
            OsStr::from_bytes(old),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let after = run_printed(&root, "git push", &[], &["-q", "origin", "feat/cafe"]);
    assert!(!after.contains(finding), "{after}");
}

#[test]
fn clears_discard_local_work() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    write(root, "seed.txt", "locally changed\n");
    prove(
        "DISCARD_LOCAL_WORK",
        "git.discard_uncommitted",
        || guard(root, "git-guard", "git reset --hard"),
        |printed| {
            let step = printed_command(printed, "DISCARD_LOCAL_WORK", None);
            assert_eq!(step, "git stash push");
            assert_passes(root, "git-guard", &step);
            run_printed(root, &step, &[], &[]);
        },
    );
    assert!(text(&run("git", root, &["stash", "show", "-p"])).contains("locally changed"));
}

#[test]
fn clears_push_without_follow_tags() {
    let dir = with_origin();
    let root = dir.path();
    git(root, &["config", "push.followTags", "true"]);
    let printed = refused(
        root,
        "exec-guard",
        "git push origin feat/x",
        "security.outward_actions",
        "PUSH_WITHOUT_FOLLOW_TAGS",
    );
    let step = printed_command(&printed, "PUSH_WITHOUT_FOLLOW_TAGS", None)
        .replace("<remote>", "origin")
        .replace("<branch>", "feat/x");
    assert_passes(root, "exec-guard", &step);
    run_printed(root, &step, &[], &[]);
    assert_eq!(head(root, "origin/feat/x"), head(root, "feat/x"));
}

#[test]
fn clears_absent_worktree() {
    let dir = ci_repo(DEFAULTS);
    let root = dir.path();
    git(root, &["worktree", "add", "-b", "task/missing", "linked"]);
    std::fs::remove_dir_all(root.join("linked")).unwrap();
    let printed = refused(
        root,
        "git-guard",
        "git worktree remove --force linked",
        "git.discard_uncommitted",
        "ABSENT_WORKTREE",
    );
    let step = printed_command(&printed, "ABSENT_WORKTREE", None);
    assert_eq!(step, "git worktree prune");
    assert_passes(root, "git-guard", &step);
    run_printed(root, &step, &[], &[]);
    assert!(!root.join(".git/worktrees/linked").exists());
    assert_passes(root, "git-guard", "printf hello");
}
