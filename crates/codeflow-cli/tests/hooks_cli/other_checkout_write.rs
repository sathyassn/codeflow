//! edit-guard keeps a session's file edits inside its own checkout.
use super::{
    codeflow, enforced_repo, git, guard_payload, run_with_stdin, shell_path, write_agent_policy,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Output;

const RULE: &str = "git.other_checkout_writes";
const BLOCKS: &str = r#"{"git":{"other_checkout_writes":"block"}}"#;

/// A main checkout with worktrees `w` and `x` under `.worktrees/`, `out`
/// beside the repository and `w/.worktrees/deep` inside `w`; `scratch` is in
/// no repository and `foreign` is another one.
struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    w: PathBuf,
    x: PathBuf,
    out: PathBuf,
    deep: PathBuf,
    scratch: PathBuf,
    foreign: PathBuf,
}

impl Fixture {
    /// A project whose policy refuses such an edit.
    fn new() -> Self {
        Self::with_policy(Some(BLOCKS))
    }

    /// A project whose policy, like every one from 4.3.1, does not name the
    /// rule.
    fn unset() -> Self {
        Self::with_policy(None)
    }

    fn with_policy(policy: Option<&str>) -> Self {
        let parent = codeflow_core::portable_path::canonicalize(&std::env::temp_dir()).unwrap();
        let temp = tempfile::tempdir_in(parent).unwrap();
        let base = codeflow_core::portable_path::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        std::fs::create_dir(&root).unwrap();
        enforced_repo(&root);
        if let Some(policy) = policy {
            write_agent_policy(&root, policy);
        }
        let w = root.join(".worktrees/w");
        let x = root.join(".worktrees/x");
        let out = base.join("out");
        let deep = w.join(".worktrees/deep");
        for (path, name) in [(&w, "w"), (&x, "x"), (&out, "out"), (&deep, "deep")] {
            let branch = format!("task/{name}");
            git(
                &root,
                &["worktree", "add", "-b", &branch, &shell_path(path)],
            );
        }
        for checkout in [&root, &w, &x, &out, &deep] {
            std::fs::create_dir(checkout.join("src")).unwrap();
        }
        let scratch = base.join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let foreign = base.join("foreign");
        std::fs::create_dir(&foreign).unwrap();
        enforced_repo(&foreign);
        Self {
            temp,
            root,
            w,
            x,
            out,
            deep,
            scratch,
            foreign,
        }
    }

    /// edit-guard on `payload`, with the start folder the harness reports.
    fn judge(&self, started: Option<&Path>, payload: &Value) -> Output {
        let mut cmd = codeflow();
        cmd.args(["hook", "edit-guard", "--contract", "3"])
            // The process folder differs from the input's on purpose: the
            // guard reads the input.
            .current_dir(&self.scratch)
            .env("HOME", self.temp.path())
            .env("USERPROFILE", self.temp.path())
            .env_remove("CLAUDE_PROJECT_DIR");
        if let Some(started) = started {
            cmd.env("CLAUDE_PROJECT_DIR", started);
        }
        run_with_stdin(&mut cmd, &payload.to_string())
    }

    fn write(&self, cwd: &Path, target: &Path) -> Output {
        self.judge(Some(cwd), &write(cwd, target))
    }
}

fn write(cwd: &Path, target: &Path) -> Value {
    json!({"tool_name": "Write", "cwd": cwd,
        "tool_input": {"file_path": target, "content": "x"}})
}

fn patch(cwd: &Path, body: &str) -> Value {
    json!({"tool_name": "apply_patch", "cwd": cwd, "tool_input": {
        "command": format!("*** Begin Patch\n{body}*** End Patch\n")}})
}

/// Collects every wrong verdict, so one run shows them all.
#[derive(Default)]
struct Verdicts(Vec<String>);

impl Verdicts {
    fn refused(&mut self, case: &str, out: &Output) {
        let err = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(2) || !err.contains(RULE) {
            self.0.push(format!("should refuse: {case}: {out:?}"));
        }
    }

    fn passes(&mut self, case: &str, out: &Output) {
        if out.status.code() != Some(0) || !out.stderr.is_empty() {
            self.0.push(format!("should pass: {case}: {out:?}"));
        }
    }

    fn check(self) {
        assert!(self.0.is_empty(), "{}", self.0.join("\n"));
    }
}

#[test]
fn an_edit_stays_in_the_sessions_own_checkout() {
    let f = Fixture::new();
    let mut verdicts = Verdicts::default();
    let all = [&f.root, &f.w, &f.x, &f.out, &f.deep];
    for own in all {
        for other in all {
            // An existing file, a new one, and a new one in missing folders.
            for file in ["README.md", "src/new.rs", "a/b/new.rs"] {
                let target = other.join(file);
                let case = format!("{} -> {}", own.display(), target.display());
                let out = f.write(own, &target);
                if own == other {
                    verdicts.passes(&case, &out);
                } else {
                    verdicts.refused(&case, &out);
                }
            }
        }
    }
    verdicts.check();
}

#[test]
fn a_session_started_in_a_subfolder_owns_its_checkout() {
    let f = Fixture::new();
    let mut verdicts = Verdicts::default();
    for own in [&f.root, &f.w] {
        let cwd = own.join("src");
        verdicts.passes("own file above", &f.write(&cwd, &own.join("README.md")));
        verdicts.passes("relative", &f.write(&cwd, Path::new("../README.md")));
        verdicts.refused("sibling", &f.write(&cwd, &f.x.join("README.md")));
    }
    for target in ["../../../README.md", "../../x/new.rs"] {
        verdicts.refused(target, &f.write(&f.w.join("src"), Path::new(target)));
    }
    // A folder under `.worktrees/` that is no checkout is the main one's.
    let ordinary = f.root.join(".worktrees/notes/a.md");
    verdicts.passes("ordinary folder", &f.write(&f.root, &ordinary));
    verdicts.refused("main's ordinary folder", &f.write(&f.w, &ordinary));
    verdicts.check();
}

#[cfg(unix)]
#[test]
fn a_link_is_judged_by_where_it_leads_and_where_it_lies() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let mut verdicts = Verdicts::default();
    symlink(&f.x, f.w.join("folder")).unwrap();
    symlink(f.x.join("README.md"), f.w.join("file")).unwrap();
    symlink(&f.x, f.scratch.join("folder")).unwrap();
    symlink(f.w.join("src"), f.w.join("home")).unwrap();
    symlink(&f.w, f.scratch.join("home")).unwrap();
    symlink(f.w.join("README.md"), f.x.join("back")).unwrap();
    symlink(f.x.join("src"), f.w.join("sub")).unwrap();
    for target in [
        f.w.join("folder/README.md"),
        f.w.join("folder/a/new.rs"),
        f.w.join("file"),
        f.scratch.join("folder/new.rs"),
        // `..` after a link climbs from where the link leads.
        f.w.join("sub/../new.rs"),
        // The link itself lies in the other checkout.
        f.x.join("back"),
    ] {
        verdicts.refused(&target.display().to_string(), &f.write(&f.w, &target));
    }
    for target in [
        f.w.join("home/new.rs"),
        f.scratch.join("home/new.rs"),
        f.w.join("home/../new.rs"),
    ] {
        verdicts.passes(&target.display().to_string(), &f.write(&f.w, &target));
    }
    // The session's own folder can be spelled through a link too.
    let alias = f.scratch.join("home");
    verdicts.passes("aliased start", &f.write(&alias, &f.w.join("new.rs")));
    verdicts.refused("aliased start", &f.write(&alias, &f.x.join("new.rs")));
    verdicts.check();
}

#[test]
fn letter_case_does_not_hide_a_checkout() {
    let f = Fixture::new();
    if !f.root.join(".WORKTREES/X").exists() {
        eprintln!("skipped: this volume tells letter case apart");
        return;
    }
    let mut verdicts = Verdicts::default();
    for target in [".WORKTREES/X/README.md", ".Worktrees/x/New/file.rs"] {
        verdicts.refused(target, &f.write(&f.w, &f.root.join(target)));
    }
    let own = f.root.join(".WORKTREES/W/README.md");
    verdicts.passes("own folder", &f.write(&f.w, &own));
    verdicts.check();
}

#[test]
fn the_shell_moving_does_not_move_a_linked_session() {
    let f = Fixture::new();
    let mut verdicts = Verdicts::default();
    // `cd` moves the input's `cwd`; the start folder stays.
    for away in [&f.x, &f.root, &f.foreign, &f.scratch] {
        let to = |target: &Path| f.judge(Some(&f.w), &write(away, target));
        let case = away.display();
        verdicts.passes(&format!("{case}: home"), &to(&f.w.join("new.rs")));
        verdicts.refused(&format!("{case}: sibling"), &to(&f.x.join("new.rs")));
        verdicts.refused(&format!("{case}: main"), &to(&f.root.join("new.rs")));
    }
    // Relative names are read from where the shell is.
    let relative = write(&f.x, Path::new("new.rs"));
    verdicts.refused("relative after cd", &f.judge(Some(&f.w), &relative));
    // A main-folder session whose shell left the repository stays in main.
    let to = |target: &Path| f.judge(Some(&f.root), &write(&f.scratch, target));
    verdicts.passes("main from scratch", &to(&f.root.join("new.rs")));
    verdicts.refused("linked from scratch", &to(&f.w.join("new.rs")));
    verdicts.check();
}

/// The harness reports the main checkout as the start of a session it runs
/// in a worktree, and names the worktree in the input's `cwd`.
#[test]
fn a_session_the_harness_runs_in_a_worktree_works_there() {
    let f = Fixture::new();
    let mut verdicts = Verdicts::default();
    let to = |target: &Path| f.judge(Some(&f.root), &write(&f.w, target));
    verdicts.passes("its worktree", &to(&f.w.join("new.rs")));
    verdicts.refused("the main checkout", &to(&f.root.join("new.rs")));
    verdicts.refused("a sibling", &to(&f.x.join("new.rs")));
    verdicts.check();
}

#[test]
fn an_isolated_subagent_owns_the_worktree_made_for_it() {
    let f = Fixture::new();
    let agent = f.root.join(".claude/worktrees/agent-1");
    git(
        &f.root,
        &["worktree", "add", "-b", "task/agent", &shell_path(&agent)],
    );
    let by = |cwd: &Path, target: &Path| {
        let mut payload = write(cwd, target);
        payload["agent_id"] = json!("agent-1");
        f.judge(Some(&f.w), &payload)
    };
    let mut verdicts = Verdicts::default();
    verdicts.passes("its worktree", &by(&agent, &agent.join("new.rs")));
    verdicts.refused("its parent's", &by(&agent, &f.w.join("new.rs")));
    // A subagent without a worktree works in its parent's checkout, also
    // when the parent's shell had moved away.
    verdicts.passes("shared", &by(&f.w, &f.w.join("new.rs")));
    verdicts.passes("shared, moved", &by(&f.x, &f.w.join("new.rs")));
    verdicts.refused("sibling, moved", &by(&f.x, &f.x.join("new.rs")));
    // The same place without a subagent is a shell that moved.
    let moved = write(&agent, &agent.join("new.rs"));
    verdicts.refused("no subagent", &f.judge(Some(&f.w), &moved));
    verdicts.check();
}

/// One call per file tool of each harness, made from `cwd` on `target`.
fn tool_calls(cwd: &Path, target: &Path) -> Vec<(&'static str, Value)> {
    let path = target.to_str().unwrap();
    let grok = |tool: &str| {
        json!({"hookEventName": "pre_tool_use", "cwd": cwd,
            "toolName": tool, "tool_name": tool,
            "toolInput": {"file_path": path}, "tool_input": {"file_path": path}})
    };
    let claude = |tool: &str, field: &str| {
        let mut call = json!({"tool_name": tool, "cwd": cwd, "tool_input": {}});
        call["tool_input"][field] = json!(path);
        call
    };
    vec![
        ("Write", claude("Write", "file_path")),
        ("Edit", claude("Edit", "file_path")),
        ("MultiEdit", claude("MultiEdit", "file_path")),
        ("NotebookEdit", claude("NotebookEdit", "notebook_path")),
        ("grok write", grok("write")),
        ("grok search_replace", grok("search_replace")),
        ("grok Write", grok("Write")),
        (
            "patch add",
            patch(cwd, &format!("*** Add File: {path}\n+x\n")),
        ),
        (
            "patch update",
            patch(cwd, &format!("*** Update File: {path}\n@@\n-a\n+b\n")),
        ),
        (
            "patch delete",
            patch(cwd, &format!("*** Delete File: {path}\n")),
        ),
    ]
}

#[test]
fn every_file_tool_of_every_harness_is_judged() {
    let f = Fixture::new();
    let mut verdicts = Verdicts::default();
    for (tool, payload) in tool_calls(&f.w, &f.x.join("README.md")) {
        verdicts.refused(tool, &f.judge(None, &payload));
    }
    for (tool, payload) in tool_calls(&f.w, &f.w.join("README.md")) {
        verdicts.passes(tool, &f.judge(None, &payload));
        // Another harness can inherit the variable from the session that
        // started it; only a Claude Code call is read with it.
        if tool.starts_with("grok") || tool.starts_with("patch") {
            verdicts.passes(tool, &f.judge(Some(&f.x), &payload));
        }
    }
    // One foreign file among several, and either end of a move.
    let theirs = shell_path(&f.x.join("README.md"));
    for body in [
        format!("*** Update File: README.md\n@@\n-a\n+b\n*** Add File: {theirs}\n+x\n"),
        format!("*** Update File: README.md\n*** Move to: {theirs}\n@@\n-a\n+b\n"),
        format!("*** Update File: {theirs}\n*** Move to: moved.md\n@@\n-a\n+b\n"),
    ] {
        verdicts.refused(&body, &f.judge(None, &patch(&f.w, &body)));
    }
    let body = "*** Update File: README.md\n*** Move to: moved.md\n@@\n-a\n+b\n";
    verdicts.passes(body, &f.judge(None, &patch(&f.w, body)));
    verdicts.check();
}

#[test]
fn places_outside_the_repositorys_checkouts_keep_their_rules() {
    let f = Fixture::new();
    let nested = f.root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-b", "main"]);
    let mut verdicts = Verdicts::default();
    for own in [&f.root, &f.w] {
        for target in [
            f.scratch.join("notes.md"),
            f.foreign.join("README.md"),
            nested.join("notes.md"),
        ] {
            let case = format!("{} -> {}", own.display(), target.display());
            verdicts.passes(&case, &f.write(own, &target));
        }
    }
    // A session with no checkout here has none to leave.
    for cwd in [&f.scratch, &f.foreign, &nested] {
        for target in [f.root.join("README.md"), f.w.join("README.md")] {
            let case = format!("{} -> {}", cwd.display(), target.display());
            verdicts.passes(&case, &f.write(cwd, &target));
        }
    }
    verdicts.check();
}

#[test]
fn a_submodule_belongs_to_the_checkout_around_it() {
    let f = Fixture::new();
    let source = shell_path(&f.foreign);
    for checkout in [&f.w, &f.x] {
        git(
            checkout,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                &source,
                "sub",
            ],
        );
    }
    let mut verdicts = Verdicts::default();
    verdicts.passes("own", &f.write(&f.w, &f.w.join("sub/README.md")));
    verdicts.refused("other", &f.write(&f.w, &f.x.join("sub/README.md")));
    let inside = f.w.join("sub");
    verdicts.passes("from inside", &f.write(&inside, &f.w.join("README.md")));
    verdicts.refused("from inside", &f.write(&inside, &f.x.join("README.md")));
    verdicts.check();
}

/// 4.3.1 let such an edit pass, so a policy that does not name the rule gets
/// a warning and the edit is made, also where a worktree cannot be read.
#[test]
fn a_policy_that_does_not_name_the_rule_warns() {
    let f = Fixture::unset();
    let own = f.w.join("README.md");
    let warned = |out: &Output, what: &str| {
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{what}: {out:?}");
        assert!(err.contains(&format!("{RULE} (warn)")), "{what}: {err}");
    };
    for target in [f.x.join("README.md"), f.root.join("src/new.rs")] {
        warned(&f.write(&f.w, &target), &target.display().to_string());
    }
    assert!(f.write(&f.w, &own).stderr.is_empty());
    // The session's own repository has a record nobody can read, and the
    // shell moved to another repository: 4.3.1 let that edit pass.
    std::fs::write(f.root.join(".git/worktrees/x/gitdir"), "nowhere\n").unwrap();
    let elsewhere = write(&f.foreign, &f.foreign.join("README.md"));
    let judged = |f: &Fixture| f.judge(Some(&f.w), &elsewhere);
    warned(&judged(&f), "unreadable registration");
    // Another repository turning the rule off does not silence the session's
    // own default warning.
    write_agent_policy(&f.foreign, r#"{"git":{"other_checkout_writes":"off"}}"#);
    warned(&judged(&f), "foreign off keeps own warn");
    // Switched off in both repositories, it says nothing.
    let quiet_fixture = Fixture::with_policy(Some(r#"{"git":{"other_checkout_writes":"off"}}"#));
    write_agent_policy(
        &quiet_fixture.foreign,
        r#"{"git":{"other_checkout_writes":"off"}}"#,
    );
    std::fs::write(
        quiet_fixture.root.join(".git/worktrees/x/gitdir"),
        "nowhere\n",
    )
    .unwrap();
    let quiet_payload = write(
        &quiet_fixture.foreign,
        &quiet_fixture.foreign.join("README.md"),
    );
    let quiet = quiet_fixture.judge(Some(&quiet_fixture.w), &quiet_payload);
    assert_eq!(quiet.status.code(), Some(0), "{quiet:?}");
    assert!(quiet.stderr.is_empty(), "{quiet:?}");
}

/// An unreadable registration refuses where the session's own repository
/// blocks, wherever the shell has moved and even when the edit targets a file
/// inside the other repository.
#[test]
fn a_moved_shell_does_not_soften_an_unreadable_registration() {
    let f = Fixture::new();
    std::fs::write(f.root.join(".git/worktrees/x/gitdir"), "nowhere\n").unwrap();
    let moved = write(&f.foreign, &f.foreign.join("README.md"));
    let out_warn = f.judge(Some(&f.w), &moved);
    assert_eq!(out_warn.status.code(), Some(2), "{out_warn:?}");
    write_agent_policy(&f.foreign, r#"{"git":{"other_checkout_writes":"off"}}"#);
    let out_off = f.judge(Some(&f.w), &moved);
    assert_eq!(out_off.status.code(), Some(2), "{out_off:?}");
}

/// When the session's own policy cannot be read on an unreadable registration,
/// edit-guard fails closed and explains why instead of taking the other
/// repository's policy.
#[test]
fn an_unreadable_session_policy_blocks_and_says_why() {
    let f = Fixture::unset();
    write_agent_policy(&f.w, "{not valid json");
    write_agent_policy(&f.foreign, r#"{"git":{"other_checkout_writes":"off"}}"#);
    std::fs::write(f.root.join(".git/worktrees/x/gitdir"), "nowhere\n").unwrap();
    let moved = write(&f.foreign, &f.foreign.join("README.md"));
    let out = f.judge(Some(&f.w), &moved);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        err.contains("cannot read the session checkout's policy"),
        "{err}"
    );
}

#[test]
fn the_shared_repositorys_policy_sets_the_level() {
    let policy = |level: &str| format!(r#"{{"git":{{"other_checkout_writes":"{level}"}}}}"#);
    for level in ["warn", "off", "allow"] {
        let f = Fixture::with_policy(Some(&policy(level)));
        let out = f.write(&f.w, &f.x.join("README.md"));
        assert_eq!(out.status.code(), Some(0), "{level}: {out:?}");
        let warned = String::from_utf8_lossy(&out.stderr).contains(RULE);
        assert_eq!(warned, level == "warn", "{level}: {out:?}");
    }
    // Moving the shell into a repository that turns the rule off does not.
    let f = Fixture::new();
    write_agent_policy(&f.foreign, &policy("off"));
    let mut verdicts = Verdicts::default();
    let moved = write(&f.foreign, &f.x.join("README.md"));
    verdicts.refused("policy elsewhere", &f.judge(Some(&f.w), &moved));
    verdicts.check();
}

#[test]
fn an_unreadable_registration_refuses_with_its_reason() {
    let f = Fixture::new();
    let own = f.w.join("README.md");
    let before = f.write(&f.w, &own);
    assert_eq!(before.status.code(), Some(0), "{before:?}");
    std::fs::write(f.root.join(".git/worktrees/x/gitdir"), "nowhere\n").unwrap();
    let out = f.write(&f.w, &own);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(err.contains("worktree registration"), "{err}");
}

/// `path` as the refusal shows it, with only the platform's separator. The
/// fixture joins names with `/`, which a plain display keeps on Windows.
fn shown(path: &Path) -> String {
    path.components().collect::<PathBuf>().display().to_string()
}

/// The refusal names the own folder, the target and the way through, and the
/// guards pass both the command it prints and the edit it recommends.
#[test]
fn the_refusal_names_a_way_that_passes() {
    let f = Fixture::new();
    let target = f.x.join("README.md");
    let out = f.write(&f.w, &target);
    let err = String::from_utf8_lossy(&out.stderr);
    for part in [
        format!("`{}`", shown(&f.w)),
        format!("`{}`", shown(&f.x)),
        format!("`{}`", shown(&target)),
        "session started in that folder".to_string(),
        "`git worktree list`".to_string(),
    ] {
        assert!(err.contains(&part), "{part} missing: {err}");
    }
    let mut verdicts = Verdicts::default();
    verdicts.passes("a session there", &f.write(&f.x, &target));
    let listing = guard_payload("git worktree list", &f.w);
    for guard in ["git-guard", "exec-guard"] {
        let mut cmd = codeflow();
        cmd.args(["hook", guard]).current_dir(&f.w);
        verdicts.passes(guard, &run_with_stdin(&mut cmd, &listing));
    }
    verdicts.check();
}

/// The refusal says in one sentence what was stopped and names the same file
/// in the session's own folder, where the edit was meant to land (TSK-1836).
#[test]
fn the_refusal_names_the_same_file_in_the_own_folder() {
    let f = Fixture::new();
    let mut missing = Vec::new();
    for (own, target, same) in [
        // A worktree session that wrote into the main folder.
        (&f.w, f.root.join("src/new.rs"), f.w.join("src/new.rs")),
        // A sister worktree, in folders that do not exist yet.
        (&f.w, f.x.join("a/b/new.rs"), f.w.join("a/b/new.rs")),
        // A main-folder session that wrote into a worktree.
        (&f.root, f.w.join("README.md"), f.root.join("README.md")),
    ] {
        let out = f.write(own, &target);
        let err = String::from_utf8_lossy(&out.stderr);
        let other = if target.starts_with(&f.x) {
            &f.x
        } else if target.starts_with(&f.w) {
            &f.w
        } else {
            &f.root
        };
        let parts = [
            format!(
                "the file edit of `{}` lands in `{}`",
                shown(&target),
                shown(other)
            ),
            format!("the same file there is `{}`", shown(&same)),
        ];
        if out.status.code() != Some(2) {
            missing.push(format!("{}: not refused: {err}", target.display()));
        }
        for part in parts {
            if !err.contains(&part) {
                missing.push(format!("{}: {part} missing: {err}", target.display()));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

/// When the same path in the session's own folder leads through a link into
/// another checkout, an edit there would be refused too, so the refusal names
/// only the own folder and no file (TSK-1836 review).
#[cfg(unix)]
#[test]
fn the_refusal_names_no_file_that_a_link_leads_away() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    // `w/linked` leads into `x`; `w/file.md` is a link to a file in `x`.
    symlink(&f.x, f.w.join("linked")).unwrap();
    std::fs::write(f.x.join("file.md"), "x").unwrap();
    symlink(f.x.join("file.md"), f.w.join("file.md")).unwrap();
    let mut wrong = Vec::new();
    for (target, proposed) in [
        (f.root.join("linked/new.rs"), f.w.join("linked/new.rs")),
        (f.root.join("file.md"), f.w.join("file.md")),
    ] {
        // The proposed path itself is refused.
        let direct = f.write(&f.w, &proposed);
        if direct.status.code() != Some(2) {
            wrong.push(format!("{}: not refused: {direct:?}", proposed.display()));
        }
        let out = f.write(&f.w, &target);
        let err = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(2) {
            wrong.push(format!("{}: not refused: {err}", target.display()));
        }
        if err.contains("the same file there") {
            wrong.push(format!("{}: names a refused file: {err}", target.display()));
        }
        let own = format!("instead of `{}`, where this session works", f.w.display());
        if !err.contains(&own) {
            wrong.push(format!("{}: {own} missing: {err}", target.display()));
        }
    }
    // A folder of the main checkout that `w` does not link away still gets
    // its same file named.
    let out = f.write(&f.w, &f.root.join("src/kept.rs"));
    let named = format!(
        "the same file there is `{}`",
        f.w.join("src/kept.rs").display()
    );
    if !String::from_utf8_lossy(&out.stderr).contains(&named) {
        wrong.push(format!("{named} missing: {out:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A hook input the guard cannot read refuses the edit, also in a worktree
/// whose own files would pass (TSK-1836).
#[test]
fn an_input_that_cannot_be_read_refuses() {
    let f = Fixture::new();
    let own = f.w.join("README.md");
    let mut verdicts = Verdicts::default();
    verdicts.passes("readable", &f.write(&f.w, &own));
    for (case, payload) in [
        ("not JSON", "{\"tool_name\": \"Write\", ".to_string()),
        ("not an object", "[]".to_string()),
        (
            "no tool_input",
            json!({"tool_name": "Write", "cwd": f.w}).to_string(),
        ),
        (
            "no path",
            json!({"tool_name": "Write", "cwd": f.w, "tool_input": {"content": "x"}}).to_string(),
        ),
        (
            "empty cwd",
            json!({"tool_name": "Write", "cwd": "",
                "tool_input": {"file_path": own, "content": "x"}})
            .to_string(),
        ),
        (
            "truncated",
            json!({"tool_name": "Write", "cwd": f.w, "tool_input_truncated": true,
                "tool_input": {"file_path": own, "content": "x"}})
            .to_string(),
        ),
    ] {
        let mut cmd = codeflow();
        cmd.args(["hook", "edit-guard", "--contract", "3"])
            .current_dir(&f.w)
            .env("HOME", f.temp.path())
            .env("USERPROFILE", f.temp.path())
            .env("CLAUDE_PROJECT_DIR", &f.w);
        let out = run_with_stdin(&mut cmd, &payload);
        let err = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(2) || !err.contains("cannot inspect edit payload") {
            verdicts.0.push(format!("should refuse: {case}: {out:?}"));
        }
    }
    verdicts.check();
}

#[test]
fn nested_invalid_head_refuses_at_block() {
    let f = Fixture::new();
    let bad_head = f.root.join("nested-bad-head");
    std::fs::create_dir(&bad_head).unwrap();
    git(&bad_head, &["init", "-b", "main"]);
    std::fs::write(bad_head.join(".git/HEAD"), "not a valid head\n").unwrap();
    let out = f.write(&f.root, &bad_head.join("README.md"));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(2),
        "malformed HEAD in nested marker must refuse at block: {out:?}"
    );
    assert!(
        err.contains("cannot inspect edit target") && err.contains("HEAD"),
        "{err}"
    );
    std::fs::remove_file(bad_head.join(".git/HEAD")).unwrap();
    let missing = f.write(&f.root, &bad_head.join("README.md"));
    let missing_err = String::from_utf8_lossy(&missing.stderr);
    assert_eq!(
        missing.status.code(),
        Some(2),
        "missing HEAD in nested marker must refuse at block: {missing:?}"
    );
    assert!(
        missing_err.contains("cannot inspect edit target"),
        "{missing_err}"
    );
}

#[test]
fn nested_unreadable_config_refuses_at_block() {
    let f = Fixture::new();
    let bad_config = f.root.join("nested-bad-config");
    std::fs::create_dir(&bad_config).unwrap();
    git(&bad_config, &["init", "-b", "main"]);
    std::fs::remove_file(bad_config.join(".git/config")).unwrap();
    std::fs::create_dir(bad_config.join(".git/config")).unwrap();
    let out = f.write(&f.root, &bad_config.join("README.md"));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(2),
        "unreadable config in nested marker must refuse at block: {out:?}"
    );
    assert!(
        err.contains("cannot inspect edit target") && err.contains("repository configuration"),
        "{err}"
    );
}

#[test]
fn nested_mismatched_registration_refuses_at_block() {
    let f = Fixture::new();
    let mismatch = f.root.join("nested-mismatch");
    git(
        &f.foreign,
        &[
            "worktree",
            "add",
            "-b",
            "task/mismatch",
            &shell_path(&mismatch),
        ],
    );
    std::fs::write(
        f.foreign.join(".git/worktrees/nested-mismatch/gitdir"),
        format!("{}\n", shell_path(&f.scratch.join(".git"))),
    )
    .unwrap();
    let out = f.write(&f.root, &mismatch.join("README.md"));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(2),
        "mismatched registration in nested marker must refuse at block: {out:?}"
    );
    assert!(
        err.contains("cannot inspect edit target") && err.contains("registration"),
        "{err}"
    );
}

#[test]
fn normal_linked_worktree_and_submodule_still_work_with_nested_check() {
    let f = Fixture::new();
    let source = shell_path(&f.foreign);
    git(
        &f.w,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &source,
            "sub",
        ],
    );
    let mut verdicts = Verdicts::default();
    verdicts.passes(
        "normal worktree own",
        &f.write(&f.w, &f.w.join("README.md")),
    );
    verdicts.refused(
        "normal worktree other",
        &f.write(&f.root, &f.w.join("README.md")),
    );
    verdicts.passes("submodule own", &f.write(&f.w, &f.w.join("sub/README.md")));
    verdicts.refused(
        "submodule other",
        &f.write(&f.root, &f.w.join("sub/README.md")),
    );
    verdicts.check();
}
